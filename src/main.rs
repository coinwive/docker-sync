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
        let target_image = format!(
            "registry.{}.aliyuncs.com/{}/{}",
            region, namespace, source_image
        );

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
