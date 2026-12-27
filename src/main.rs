use adb_client::{tcp::ADBTcpDevice, ADBDeviceExt};
use serde_json::{json, Value};
use std::env;
use std::io::Read;
use std::net::SocketAddr;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;
use tiny_http::{Header, Method, Request, Response, Server, StatusCode};
use wait_timeout::ChildExt;

const PAGE_PATH: &str = "/usr/local/share/bravia-remote/index.html";
const TIMEOUT: Duration = Duration::from_secs(5);

struct Remote {
    ip: String,
    origin: String,
    commands: Mutex<()>,
}

fn isolated_adb(args: &[&str]) -> Result<String, String> {
    let executable = env::current_exe().map_err(|_| "无法定位遥控程序".to_string())?;
    let mut child = Command::new(executable)
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|_| "无法启动电视连接进程".to_string())?;
    match child.wait_timeout(TIMEOUT) {
        Ok(Some(_)) => (),
        _ => {
            let _ = child.kill();
            let _ = child.wait();
            return Err("电视连接超时，请稍后重试".into());
        }
    }
    let output = child.wait_with_output().map_err(|_| "ADB 返回异常".to_string())?;
    if !output.status.success() {
        eprintln!("ADB direct request failed: {}", String::from_utf8_lossy(&output.stderr).trim());
        return Err("电视 ADB 连接或指令执行失败".into());
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

fn direct_shell(command: &str) -> Result<String, String> {
    let ip = env::var("TV_IP").map_err(|_| "请设置 TV_IP 环境变量".to_string())?;
    let address: SocketAddr = format!("{ip}:5555").parse().map_err(|_| "电视地址无效".to_string())?;
    let key = env::var("ADB_KEY_PATH").unwrap_or_else(|_| "/home/remote/.android/adbkey".into());
    if !Path::new(&key).is_file() {
        return Err("ADB 授权文件不存在".into());
    }
    let device = ADBTcpDevice::new_with_custom_private_key(address, &key).map_err(|e| e.to_string())?;
    // Direct ADB uses the legacy shell channel, so read an explicit exit marker.
    // Commands originate exclusively from the fixed allowlist below.
    let command = format!("{command}; printf '\\n__BRAVIA_EXIT__%d\\n' \"$?\"");
    let mut stdout = Vec::new();
    device.shell_command(&command, Some(&mut stdout), None).map_err(|e| e.to_string())?;
    let output = String::from_utf8_lossy(&stdout);
    let (text, status) = output.rsplit_once("__BRAVIA_EXIT__").ok_or_else(|| "ADB 未返回执行结果".to_string())?;
    if status.trim() != "0" { return Err("电视 shell 指令执行失败".into()); }
    Ok(text.trim().to_owned())
}

impl Remote {

    fn power_status(&self) -> &'static str {
        let payload = json!({"method":"getPowerStatus","params":[],"id":1,"version":"1.0"});
        let url = format!("http://{}/sony/system", self.ip);
        let response = minreq::post(url)
            .with_header("Content-Type", "application/json")
            .with_timeout(2)
            .with_body(payload.to_string())
            .send();
        let Ok(response) = response else { return "unreachable"; };
        if response.status_code != 200 { return "unreachable"; }
        let data: Result<Value, _> = serde_json::from_slice(response.as_bytes());
        match data.ok().and_then(|value| value["result"][0]["status"].as_str().map(str::to_owned)).as_deref() {
            Some("active") => "active",
            Some("standby") => "standby",
            _ => "unknown",
        }
    }

    fn execute(&self, name: &str) -> Result<(), String> {
        let _guard = self.commands.lock().map_err(|_| "遥控服务内部错误".to_string())?;
        // The library has no bounded handshake/session read timeout. Running the
        // same Rust binary in a short-lived child guarantees a deadline and
        // drops the direct connection on failure without replaying a key.
        isolated_adb(&["--adb-action", name])?;
        Ok(())
    }
}

enum Action {
    Key(&'static str),
    App(&'static str),
}

fn action(name: &str) -> Option<Action> {
    let key = match name {
        "on" => "224", "off" => "223", "up" => "19", "down" => "20",
        "left" => "21", "right" => "22", "ok" => "23", "back" => "4",
        "home" => "3", "menu" => "82", "volume_up" => "24", "volume_down" => "25",
        "mute" => "164", "play_pause" => "85", "rewind" => "89", "fast_forward" => "90",
        "channel_up" => "166", "channel_down" => "167", "input" => "178",
        "hdmi1" => "243", "hdmi2" => "244", "hdmi3" => "245", "hdmi4" => "246",
        "settings" => "176",
        "live_tv" => return Some(Action::App("com.chinablue.tv/top.yogiczy.mytv.tv.MainActivity")),
        "tencent" => return Some(Action::App("com.ktcp.tvvideo/com.ktcp.video.activity.MainActivity")),
        "youku" => return Some(Action::App("com.cibn.tv/com.youku.tv.home.activity.HomeActivity")),
        "iqiyi" => return Some(Action::App("com.gitvdemo.video/com.gala.video.app.epg.HomeActivity")),
        _ => return None,
    };
    Some(Action::Key(key))
}

fn header(request: &Request, name: &str) -> Option<String> {
    request.headers().iter()
        .find(|header| header.field.as_str().as_str().eq_ignore_ascii_case(name))
        .map(|header| header.value.as_str().to_owned())
}

fn respond(request: Request, status: u16, body: String, content_type: &str) {
    let response = Response::from_string(body)
        .with_status_code(StatusCode(status))
        .with_header(Header::from_bytes("Content-Type", content_type).unwrap())
        .with_header(Header::from_bytes("Cache-Control", "no-store").unwrap());
    let _ = request.respond(response);
}

fn json_response(request: Request, status: u16, body: Value) {
    respond(request, status, body.to_string(), "application/json; charset=utf-8");
}

fn handle(mut request: Request, remote: &Remote) {
    let path = request.url().split('?').next().unwrap_or("").to_owned();
    match (request.method(), path.as_str()) {
        (&Method::Get, "/") => match std::fs::read_to_string(PAGE_PATH) {
            Ok(page) => respond(request, 200, page, "text/html; charset=utf-8"),
            Err(_) => json_response(request, 503, json!({"detail":"遥控器页面不可用"})),
        },
        (&Method::Get, "/healthz") => json_response(request, 200, json!({"ok":true})),
        (&Method::Get, "/api/status") => json_response(request, 200, json!({"power":remote.power_status(),"tv_ip":remote.ip})),
        (&Method::Post, "/api/command") => {
            let origin = header(&request, "Origin");
            if header(&request, "X-Remote-Client").as_deref() != Some("bravia")
                || origin.as_deref().is_some_and(|value| value != remote.origin) {
                return json_response(request, 403, json!({"detail":"请求来源无效"}));
            }
            let mut body = String::new();
            if request.as_reader().take(4097).read_to_string(&mut body).is_err() || body.len() > 4096 {
                return json_response(request, 400, json!({"detail":"请求内容无效"}));
            }
            let name = serde_json::from_str::<Value>(&body).ok().and_then(|value| value["action"].as_str().map(str::to_owned));
            let Some(name) = name else {
                return json_response(request, 400, json!({"detail":"缺少遥控指令"}));
            };
            let Some(_) = action(&name) else {
                return json_response(request, 400, json!({"detail":"未知遥控指令"}));
            };
            match remote.execute(&name) {
                Ok(()) => json_response(request, 200, json!({"ok":true,"action":name})),
                Err(error) => json_response(request, 503, json!({"detail":error})),
            }
        }
        _ => json_response(request, 404, json!({"detail":"未找到接口"})),
    }
}

fn main() {
    let mut args = env::args().skip(1);
    if let Some(mode) = args.next() {
        let result = match mode.as_str() {
            "--adb-probe" => direct_shell("getprop ro.product.model"),
            "--adb-action" => match args.next().as_deref().and_then(action) {
                Some(Action::Key(key)) => direct_shell(&format!("input keyevent {key}")),
                Some(Action::App(component)) => direct_shell(&format!("am start -n {component}")).and_then(|output| {
                    if output.contains("Error:") || output.contains("Exception") {
                        Err("应用启动失败".into())
                    } else { Ok(output) }
                }),
                None => Err("未知遥控指令".into()),
            },
            _ => Err("未知运行模式".into()),
        };
        match result {
            Ok(output) => println!("{output}"),
            Err(error) => { eprintln!("{error}"); std::process::exit(1); }
        }
        return;
    }
    let ip = env::var("TV_IP").expect("请设置 TV_IP 环境变量");
    let origin = env::var("REMOTE_ORIGIN").expect("请设置 REMOTE_ORIGIN 环境变量");
    let remote = Arc::new(Remote {
        ip, origin, commands: Mutex::new(()),
    });
    let server = Arc::new(Server::http("0.0.0.0:8088").expect("无法监听遥控服务端口"));
    println!("BRAVIA remote listening on :8088");
    thread::scope(|scope| {
        for _ in 0..4 {
            let server = Arc::clone(&server);
            let remote = Arc::clone(&remote);
            scope.spawn(move || {
                for request in server.incoming_requests() {
                    handle(request, &remote);
                }
            });
        }
    });
}
