use super::*;
use serde_json::json;
use std::os::unix::fs::symlink;
use tempfile::tempdir;

fn metadata(root: &Path) -> Value {
    json!({
        "target_directory": root.join("src/build-output"),
        "packages": [
            {"manifest_path": root.join("other/Cargo.toml"), "id": "other"},
            {
                "manifest_path": root.join("Cargo.toml"),
                "id":"path#site",
                "targets":[
                    {"name":"site_lib","kind":["lib"]},
                    {"name":"website","kind":["bin"],"src_path":root.join("src/main.rs")},
                ],
            }
        ]
    })
}

#[test]
fn select_only_the_app_artifact_including_fresh_builds() -> io::Result<()> {
    let root = tempdir()?;
    let path = root.path();
    let mut document = metadata(path);
    assert_eq!(Project::select(path, &document)?.binary, "website");
    document["packages"][1]["targets"]
        .as_array_mut()
        .unwrap()
        .push(json!({"name":"worker", "kind":["bin"], "src_path":path.join("src/bin/worker.rs")}));
    assert!(Project::select(path, &document).is_err());
    document["packages"][1]["default_run"] = "website".into();
    let project = Project::select(path, &document)?;
    let executable = path.join("custom target/app server");
    fs::create_dir(executable.parent().unwrap())?;
    fs::write(&executable, "")?;
    let artifact = |package: &str, name: &str| {
        json!({
            "reason":"compiler-artifact", "fresh":true, "package_id":package,
            "target":{"name":name,"kind":["bin"]}, "executable":executable,
        })
    };
    let wrong = format!(
        "{}\n{}\n",
        artifact("other", "website"),
        artifact("path#site", "worker")
    );
    assert!(project.executable(wrong.as_bytes()).is_err());
    let stream = format!("{wrong}{}\n", artifact("path#site", "website"));
    assert_eq!(project.executable(stream.as_bytes())?, executable);
    Ok(())
}

#[test]
fn watch_app_inputs_and_ignore_generated_files_and_symlink_cycles() -> io::Result<()> {
    let tmp = tempdir()?;
    let root = tmp.path();
    let project = Project::select(root, &metadata(root))?;
    fs::create_dir(root.join("src"))?;
    fs::write(root.join("Cargo.toml"), "[package]")?;
    fs::write(root.join("src/main.rs"), "a")?;
    let first = project.snapshot(root)?;
    symlink(root, root.join("src/loop"))?;
    for file in [
        "Cargo.lock",
        ".local/db.sqlite",
        "migrations/00001.json",
        "target/debug/website",
        "src/.cache/notes",
        "src/main.rs~",
        "src/build-output/debug/website",
        "assets/node_modules/react/index.js",
        "static/dist/app.js",
    ] {
        let file = root.join(file);
        fs::create_dir_all(file.parent().unwrap())?;
        fs::write(file, b"generated")?;
    }
    assert!(project.snapshot(root)? == first);
    // Editors may replace a file atomically without changing its length.
    fs::write(root.join("src/replacement"), "b")?;
    fs::rename(root.join("src/replacement"), root.join("src/main.rs"))?;
    let changed = project.snapshot(root)?;
    assert!(changed != first);
    assert!(!targets_changed(root, &first, &changed));
    fs::create_dir(root.join("templates"))?;
    fs::write(root.join("templates/page.html"), "new page")?;
    let view = project.snapshot(root)?;
    assert!(view != changed);
    fs::remove_file(root.join("templates/page.html"))?;
    assert!(project.snapshot(root)? == changed);
    fs::create_dir(root.join("src/bin"))?;
    fs::write(root.join("src/bin/worker.rs"), "")?;
    assert!(targets_changed(root, &changed, &project.snapshot(root)?));
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn completed_compilers_preserve_their_exit_status() -> io::Result<()> {
    for code in [0, 23] {
        let mut child = Group::start(Command::new("sh").arg("-c").arg(format!("exit {code}")))?;
        assert_eq!(child.wait().await?.code(), Some(code));
    }
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn a_server_and_its_waiting_child_receive_the_stop_signal() -> io::Result<()> {
    let tmp = tempdir()?;
    let mut server = Command::new("sh");
    server.current_dir(tmp.path()).args([
        "-c",
        r#"
        trap 'echo stopped > stopped; exit 0' TERM
        sleep 30 &
        echo ready > ready
        wait
    "#,
    ]);
    let group = Group::start(&mut server)?;
    tokio::time::timeout(Duration::from_secs(3), async {
        while !tmp.path().join("ready").exists() {
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .map_err(io::Error::other)?;
    group.stop().await?;
    assert_eq!(fs::read_to_string(tmp.path().join("stopped"))?, "stopped\n");
    Ok(())
}
