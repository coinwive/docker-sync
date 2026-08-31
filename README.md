# docker-sync

一个用于批量同步 Docker 镜像到阿里云容器镜像服务（ACR）的 Rust 工具。

## 功能特性

- 批量同步 Docker Hub、GHCR 等公共仓库的镜像到阿里云 ACR
- 自动解析并规范化镜像名称（支持多级路径）
- 自动移除 registry 前缀（如 `ghcr.io`、`docker.io`）
- 将多级路径转换为单级仓库名（ACR 限制）
- 自动转换为小写格式
- 保留镜像 tag
- 支持注释和空行（在 `images.txt` 中）

## 使用方法

### 本地使用

1. **配置环境变量**

```bash
export ALIYUN_REGION="cn-shanghai"
export ALIYUN_NAMESPACE="your-namespace"
```

2. **登录阿里云 ACR**

```bash
docker login registry.cn-shanghai.aliyuncs.com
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

项目包含一个 GitHub Actions workflow，可通过手动触发执行同步。

**所需 Secrets：**

- `ALIYUN_USERNAME`: 阿里云 ACR 用户名
- `ALIYUN_PASSWORD`: 阜里云 ACR 密码
- `ALIYUN_REGION`: 阿里云地域（如 `cn-shanghai`）
- `ALIYUN_NAMESPACE`: 阿里云命名空间

在 GitHub 仓库设置中添加上述 secrets 后，即可通过 Actions 页面手动触发同步。

## 镜像名称转换规则

工具会自动转换镜像名称以符合 ACR 规范：

| 源镜像 | 目标镜像 (ACR) |
|--------|----------------|
| `oryd/hydra:v2.3.0` | `registry.{region}.aliyuncs.com/{namespace}/oryd-hydra:v2.3.0` |
| `ghcr.io/user/repo:v1.0` | `registry.{region}.aliyuncs.com/{namespace}/user-repo:v1.0` |
| `nginx:latest` | `registry.{region}.aliyuncs.com/{namespace}/nginx:latest` |

**转换说明：**

- 移除 registry 主机名前缀（如 `ghcr.io`、`docker.io`）
- 将路径中的 `/` 替换为 `-`
- 全部转为小写
- 保留原始 tag

## 环境变量

| 变量名 | 必需 | 说明 |
|--------|------|------|
| `ALIYUN_REGION` | 是 | 阿里云地域代码（如 `cn-shanghai`） |
| `ALIYUN_NAMESPACE` | 是 | ACR 命名空间 |

## 构建与安装

```bash
# 编译
cargo build --release

# 安装
cargo install --path .
```

## 注意事项

- 确保已安装 Docker 并已登录阿里云 ACR
- 确保 `images.txt` 文件存在于项目根目录
- 同步过程中需要足够的磁盘空间
- 建议在非生产环境先测试

## License

MIT
