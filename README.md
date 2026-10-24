# docker-sync

一个用于批量同步 Docker 镜像到华为云容器镜像服务（SWR）的 Rust 工具。

## 功能特性

- 批量同步 Docker Hub、GHCR 等公共仓库的镜像到华为云 SWR
- 自动解析并规范化镜像名称（支持多级路径）
- 自动移除 registry 前缀（如 `ghcr.io`、`docker.io`）
- 将多级路径转换为单级仓库名（SWR 组织下的单级镜像名）
- 自动转换为小写格式
- 保留镜像 tag
- 支持多架构构建与同步（AMD64 / ARM64 multi-arch manifest）
- 支持注释和空行（在 `images.txt` 中）

## 使用方法

### 本地使用

1. **配置环境变量**

```bash
export HUAWEI_REGION="cn-east-3"
export HUAWEI_ORGANIZATION="your-organization"
```

> 注：也可以使用 `SWR_REGION` 和 `SWR_ORGANIZATION`。

2. **登录华为云 SWR**

根据华为云容器镜像服务控制台提供的登录指令进行登录：

```bash
docker login -u <username> -p <password> swr.<region>.myhuaweicloud.com
```

例如：
```bash
docker login -u cn-east-3@XXXXXX -p XXXXXX swr.cn-east-3.myhuaweicloud.com
```

3. **编辑 images.txt**

在 `images.txt` 中添加需要同步的镜像，每行一个：

```txt
oryd/hydra:v2.3.0
# 这是注释
nginx:latest
ghcr.io/user/repo:v1.0
```

4. **运行同步工具**

```bash
cargo run --release
```

### GitHub Actions

项目包含专属的 GitHub Actions workflow（`.github/workflows/huawei-sync.yml`）：
- 支持在 Actions 页面手动触发执行同步
- 当向 `huawei` 分支推送且 `images.txt` 变更时会自动触发同步

**所需 Secrets：**

- `HUAWEI_USERNAME`（或 `SWR_USERNAME`）: 华为云 SWR 登录用户名（如 `cn-east-3@...`）
- `HUAWEI_PASSWORD`（或 `SWR_PASSWORD`）: 华为云 SWR 登录密码 / 临时登录指令中的密码
- `HUAWEI_REGION`（或 `SWR_REGION`）: 华为云地域代码（如 `cn-east-3`）
- `HUAWEI_ORGANIZATION`（或 `SWR_ORGANIZATION`）: 华为云 SWR 组织名称

在 GitHub 仓库设置中添加上述 secrets 后，即可通过 Actions 页面手动触发同步。

## 镜像名称转换规则

工具会自动转换镜像名称以符合华为云 SWR 规范：

| 源镜像 | 目标镜像 (SWR) |
|--------|----------------|
| `oryd/hydra:v2.3.0` | `swr.{region}.myhuaweicloud.com/{organization}/oryd-hydra:v2.3.0` |
| `ghcr.io/user/repo:v1.0` | `swr.{region}.myhuaweicloud.com/{organization}/user-repo:v1.0` |
| `nginx:latest` | `swr.{region}.myhuaweicloud.com/{organization}/nginx:latest` |

**转换说明：**

- 移除 registry 主机名前缀（如 `ghcr.io`、`docker.io`）
- 将路径中的 `/` 替换为 `-`
- 全部转为小写
- 保留原始 tag

## 环境变量

| 变量名 | 必需 | 说明 |
|--------|------|------|
| `HUAWEI_REGION` / `SWR_REGION` | 是 | 华为云地域代码（如 `cn-east-3`） |
| `HUAWEI_ORGANIZATION` / `SWR_ORGANIZATION` | 是 | 华为云 SWR 组织名称 |

## 构建与安装

```bash
# 编译
cargo build --release

# 安装
cargo install --path .
```

## 注意事项

- 确保已安装 Docker 并已登录华为云 SWR
- 确保在华为云 SWR 控制台已创建对应的组织（Organization）
- 确保 `images.txt` 文件存在于项目根目录
- 同步过程中需要足够的磁盘空间
- 建议在非生产环境先测试

## License

MIT
