use std::env;
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::process::Command;

fn run(cmd: &str, args: &[&str]) {
    println!("Running: {} {}", cmd, args.join(" "));
    let status = Command::new(cmd)
        .args(args)
        .status()
        .expect("failed to execute command");

    if !status.success() {
        panic!("Command {} {:?} failed with {:?}", cmd, args, status);
    }
}

fn main() {
    // 从环境变量获取 Aliyun 配置
    let region = env::var("ALIYUN_REGION").expect("ALIYUN_REGION not set");
    let namespace = env::var("ALIYUN_NAMESPACE").expect("ALIYUN_NAMESPACE not set");

    // 打开 images.txt
    let file = File::open("images.txt").expect("failed to open images.txt");
    let reader = BufReader::new(file);

    for line in reader.lines() {
        let line = line.expect("failed to read line");
        let line = line.trim();

        // 跳过空行和注释行
        if line.is_empty() || line.trim_start().starts_with('#') {
            continue;
        }

        let source_image = line;

        // 解析并规范化仓库名：
        // - ACR 仓库名不支持多级路径（不允许包含 "/"）
        // - 去除源镜像中的 registry 前缀（如 ghcr.io、docker.io 等）
        // - 将剩余的多级路径用 "-" 连接，保留 tag
        let (name_with_path, tag_opt) = match source_image.rsplit_once(':') {
            // 注意：此处简单处理，不支持形如 host:port/repo 的复杂解析，但满足当前使用场景
            Some((name, tag)) if !name.contains('@') => (name.to_string(), Some(tag.to_string())),
            _ => (source_image.to_string(), None),
        };

        // 去除可能的 registry 前缀（第一段若包含 '.' 或 ':'，判定为 registry 主机名）
        let mut parts = name_with_path.split('/');
        let first = parts.next().unwrap_or("");
        let repo_path = if first.contains('.') || first.contains(':') || first == "localhost" {
            parts.collect::<Vec<_>>().join("/")
        } else {
            // 没有 registry 前缀
            std::iter::once(first)
                .chain(parts)
                .collect::<Vec<_>>()
                .join("/")
        };

        // 将多级路径用 '-' 合并为单级仓库名
        let mut single_level_repo = repo_path.replace('/', "-");
        // ACR 仓库名要求小写
        single_level_repo.make_ascii_lowercase();

        // 组装目标镜像（保留 tag，若无则不添加）
        let target_image = match tag_opt {
            Some(tag) => format!(
                "registry.{}.aliyuncs.com/{}/{}:{}",
                region, namespace, single_level_repo, tag
            ),
            None => format!(
                "registry.{}.aliyuncs.com/{}/{}",
                region, namespace, single_level_repo
            ),
        };

        println!("=== Syncing {} -> {} ===", source_image, target_image);

        // docker pull
        run("docker", &["pull", source_image]);

        // docker tag
        run("docker", &["tag", source_image, &target_image]);

        // docker push
        run("docker", &["push", &target_image]);

        println!("✔ Finished syncing {}\n", source_image);
    }
}
