# Sony BRAVIA 电视网页遥控器 | Sony BRAVIA Web Remote

一个基于 Rust 的轻量级 Sony BRAVIA（索尼）Android TV 局域网遥控器。在 NAS、家庭服务器或 Docker 主机上运行服务后，手机、平板和电脑可以通过浏览器操作电视，无需在手机或电视上额外安装遥控器应用。

A lightweight, self-hosted web remote for compatible Sony BRAVIA Android TVs. Control your TV from a browser on the local network using direct ADB over TCP and Sony's REST API.

## 功能

- 开关机、方向键、确认、返回、主页、菜单和设置。
- 音量、静音、频道切换、播放暂停、快进和快退。
- 输入源选择、HDMI 1–4 快捷切换。
- 腾讯视频、优酷、爱奇艺、电视直播应用快捷入口。
- 读取电视的开机、待机或连接状态。
- 响应式中文界面，适配手机竖屏、平板和桌面浏览器。
- Rust 后端，直接使用 ADB TCP 协议，无需在容器内运行系统 ADB 客户端或常驻 ADB daemon。

## 工作原理

浏览器 → Rust HTTP 服务 → 局域网 ADB（电视端口 5555），通过 Sony REST API 查询电源状态。预定义指令映射、请求来源检查和 5 秒 ADB 超时机制用于约束遥控请求；单次失败不会自动重发按键。

## 部署

需要一台运行 Docker Compose 的局域网主机，以及支持并已启用 TCP ADB 调试的 Sony BRAVIA Android TV。电视型号、系统版本、调试方式和 REST API 权限会影响兼容性。

1. 克隆仓库并进入项目目录。

   ```sh
   git clone https://github.com/zhouji1990ing/bravia-remote.git
   cd bravia-remote
   cp .env.example .env
   ```

2. 编辑 `.env`，将示例地址替换为实际局域网地址。

   | 变量 | 作用 |
   | --- | --- |
   | `TV_IP` | 电视的 IPv4 地址 |
   | `WEB_BIND_IP` | Docker 主机的局域网 IPv4 地址 |
   | `WEB_PORT` | 遥控器的外部端口，默认 8088 |
   | `REMOTE_ORIGIN` | 浏览器访问服务的完整来源，例如 `http://192.0.2.10:8088` |
   | `ADB_KEY_FILE` | 已获电视授权的 ADB RSA 私钥文件路径 |

   `.env.example` 中的 IP 是文档专用示例地址。部署时必须使用自己的地址，`REMOTE_ORIGIN` 必须与浏览器实际访问的协议、地址及端口一致。

3. 在电视的开发者选项中开启适用的 ADB 调试和 TCP 5555 连接功能。使用 Android Platform Tools 在可信设备上执行 `adb connect <TV_IP>:5555`，在电视上批准该设备的调试授权。此版本已验证使用未加密的 PKCS#8 PEM 格式 RSA 私钥。将已授权的 ADB 私钥（通常位于运行 ADB 的用户目录 `.android/adbkey`）安全转换并保存到 Docker 主机的 `adb-auth/adbkey`。如原始私钥已在 Docker 主机上，可用以下命令转换；若在另一台设备上，则先通过安全通道传输。容器用户（UID 10001）需要读取私钥，同时应限制其他用户权限。

   ```sh
   mkdir -p adb-auth
   (umask 077; openssl pkcs8 -topk8 -nocrypt -in ~/.android/adbkey -out adb-auth/adbkey)
   sudo chown 10001:10001 adb-auth/adbkey
   sudo chmod 600 adb-auth/adbkey
   ```

4. 启动服务。

   ```sh
   docker compose -f compose.rust.yaml up -d --build
   docker compose -f compose.rust.yaml ps
   ```

   浏览器打开 `REMOTE_ORIGIN` 对应地址。可通过以下命令检查 ADB 授权连接：

   ```sh
   docker compose -f compose.rust.yaml exec bravia-remote /usr/local/bin/bravia-remote --adb-probe
   ```

## API

| 方法 | 路径 | 作用 |
| --- | --- | --- |
| GET | `/healthz` | 服务健康状态 |
| GET | `/api/status` | 电视电源与连接状态 |
| POST | `/api/command` | 发送预定义遥控指令 |

发送静音指令示例（将示例地址替换为实际服务地址）。

```sh
curl -X POST 'http://192.0.2.10:8088/api/command' \
  -H 'Content-Type: application/json' \
  -H 'X-Remote-Client: bravia' \
  -d '{"action":"mute"}'
```

## 兼容性与安全

- 电视需支持已授权的 ADB TCP 连接。部分型号的 Sony REST API 需要额外认证，此版本使用无需认证的电源查询接口。
- 应用快捷键依赖电视上已安装的版本及对应 Android 组件名称；可以在 `src/main.rs` 的指令映射中调整。
- HDMI、深度待机唤醒和应用启动行为因电视型号、系统版本及电源设置而异。
- 服务面向可信局域网，没有用户登录鉴权。请勿将服务或电视 ADB 端口直接暴露至公网。ADB 私钥应只读挂载，不应提交到 Git。
- 该项目为独立开发的遥控工具，与 Sony 官方无隶属关系。

## 技术栈

Rust、tiny_http、adb_client、Sony REST API、HTML/CSS/JavaScript、Docker Compose。依赖由 `Cargo.lock` 锁定。
