use std::env;
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::process::Command;

#[derive(Clone, Copy)]
struct Platform {
    name: &'static str,
    architecture: &'static str,
}

const PLATFORMS: [Platform; 2] = [
    Platform {
        name: "linux/amd64",
        architecture: "amd64",
    },
    Platform {
        name: "linux/arm64",
        architecture: "arm64",
    },
];

fn run(cmd: &str, args: &[&str]) {
    println!("Running: {} {}", cmd, args.join(" "));
    let status = Command::new(cmd)
        .args(args)
        .status()
        .expect("failed to execute command");

    assert!(
        status.success(),
        "Command {cmd} {args:?} failed with {status:?}"
    );
}

fn split_repository_and_tag(source_image: &str) -> (&str, &str) {
    // digest 用于锁定源镜像内容，但不能直接作为目标镜像的 tag。
    let name = source_image
        .split_once('@')
        .map_or(source_image, |(name, _)| name);
    let last_slash = name.rfind('/');
    let last_colon = name.rfind(':');

    match last_colon {
        Some(colon) if last_slash.is_none_or(|slash| colon > slash) => {
            (&name[..colon], &name[colon + 1..])
        }
        _ => (name, "latest"),
    }
}

fn target_image(source_image: &str, region: &str, namespace: &str) -> String {
    let (name_with_path, tag) = split_repository_and_tag(source_image);

    // 去除 registry 前缀，并将多级路径转换为 ACR 使用的单级仓库名。
    let mut parts = name_with_path.split('/');
    let first = parts.next().unwrap_or("");
    let repo_path = if first.contains('.') || first.contains(':') || first == "localhost" {
        parts.collect::<Vec<_>>().join("/")
    } else {
        std::iter::once(first)
            .chain(parts)
            .collect::<Vec<_>>()
            .join("/")
    };

    let mut single_level_repo = repo_path.replace('/', "-");
    single_level_repo.make_ascii_lowercase();

    format!("registry.{region}.aliyuncs.com/{namespace}/{single_level_repo}:{tag}")
}

fn architecture_image(target_image: &str, platform: Platform) -> String {
    format!("{target_image}-{}", platform.architecture)
}

fn sync_image(source_image: &str, target_image: &str) {
    let architecture_images = PLATFORMS.map(|platform| {
        let image = architecture_image(target_image, platform);

        println!(
            "--- Syncing platform {}: {} -> {} ---",
            platform.name, source_image, image
        );
        run(
            "docker",
            &["pull", "--platform", platform.name, source_image],
        );
        run("docker", &["tag", source_image, &image]);
        run("docker", &["push", &image]);

        image
    });

    // 合并两个架构镜像，最终 tag 会由 Docker 客户端按运行平台自动选择。
    run(
        "docker",
        &[
            "manifest",
            "create",
            target_image,
            &architecture_images[0],
            &architecture_images[1],
        ],
    );

    for (platform, image) in PLATFORMS.into_iter().zip(&architecture_images) {
        run(
            "docker",
            &[
                "manifest",
                "annotate",
                target_image,
                image,
                "--os",
                "linux",
                "--arch",
                platform.architecture,
            ],
        );
    }

    run("docker", &["manifest", "push", "--purge", target_image]);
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
        let target_image = target_image(source_image, &region, &namespace);

        println!("=== Syncing {source_image} -> {target_image} ===");
        sync_image(source_image, &target_image);

        println!("✔ Finished syncing {source_image}\n");
    }
}

#[cfg(test)]
mod tests {
    use super::{PLATFORMS, architecture_image, split_repository_and_tag, target_image};

    #[test]
    fn splits_explicit_and_implicit_tags() {
        assert_eq!(
            split_repository_and_tag("ghcr.io/user/repo:v1.0"),
            ("ghcr.io/user/repo", "v1.0")
        );
        assert_eq!(
            split_repository_and_tag("localhost:5000/user/repo"),
            ("localhost:5000/user/repo", "latest")
        );
    }

    #[test]
    fn builds_acr_target_image() {
        assert_eq!(
            target_image("ghcr.io/User/Repo:v1.0", "cn-shanghai", "example"),
            "registry.cn-shanghai.aliyuncs.com/example/user-repo:v1.0"
        );
        assert_eq!(
            target_image("nginx", "cn-shanghai", "example"),
            "registry.cn-shanghai.aliyuncs.com/example/nginx:latest"
        );
    }

    #[test]
    fn appends_architecture_to_target_tag() {
        let target = "registry.cn-shanghai.aliyuncs.com/example/nginx:latest";

        assert_eq!(
            architecture_image(target, PLATFORMS[0]),
            "registry.cn-shanghai.aliyuncs.com/example/nginx:latest-amd64"
        );
        assert_eq!(
            architecture_image(target, PLATFORMS[1]),
            "registry.cn-shanghai.aliyuncs.com/example/nginx:latest-arm64"
        );
    }
}
