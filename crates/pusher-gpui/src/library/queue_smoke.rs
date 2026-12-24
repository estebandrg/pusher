use crate::{client, media, render_paths};
use std::{
    env, fs,
    path::PathBuf,
    thread,
    time::{Duration, Instant},
};

#[test]
#[ignore = "run through scripts/check-media-queue.sh with an isolated daemon"]
fn media_queue_round_trip() {
    let root = PathBuf::from(env::var_os("SMOKE_ROOT").unwrap());
    let source = root.join("photo fixture.png");
    let library = root.join("isolated data/media");
    let imported = media::import(&library, &source).expect("import image fixture");
    assert_eq!(imported, library.join("photo fixture.png"));
    let png = fs::read(source).unwrap();
    assert_eq!(fs::read(&imported).unwrap(), png);
    let project = media::prepare(&library, &[imported]).expect("prepare media project");
    assert_eq!(fs::read(project.join("assets/asset-1.png")).unwrap(), png);
    let html = fs::read_to_string(project.join("index.html")).unwrap();
    assert!(html.contains(r#"data-width="1080" data-height="1920""#));
    assert!(html.contains(r#"src="assets/asset-1.png" data-start="0" data-duration="2""#));
    assert!(project.to_str().unwrap().contains(' '));

    let paths = render_paths::RenderPaths::new(
        project.clone(),
        root.join("render outputs"),
        "result.mp4".into(),
        true,
    )
    .unwrap();
    assert_eq!(
        paths.project.canonicalize().unwrap(),
        project.canonicalize().unwrap()
    );
    let client = client::DaemonClient::from_env();
    let delay = Duration::from_millis(50);
    let start = Instant::now();
    while !client.ping() {
        assert!(
            start.elapsed() < Duration::from_secs(3),
            "daemon never answered ping"
        );
        thread::sleep(delay);
    }
    let reply = client
        .enqueue(
            paths.project.to_str().unwrap(),
            paths.output.to_str().unwrap(),
        )
        .expect("enqueue over Unix socket");
    let id = reply
        .strip_prefix("ok ")
        .and_then(|id| id.parse::<i64>().ok())
        .filter(|&id| id > 0)
        .unwrap_or_else(|| panic!("unexpected enqueue reply: {reply}"));
    let start = Instant::now();
    loop {
        let status = client.status(id).expect("poll job status over Unix socket");
        match status.as_str() {
            "failed: render failed: smoke: intentional fake HyperFrames render failure" => break,
            "queued" | "rendering" if start.elapsed() < Duration::from_secs(5) => {
                thread::sleep(delay)
            }
            _ => panic!("unexpected job {id} status: {status}"),
        }
    }
    assert!(!paths.actual_output.exists());
    if let Some(fixture) = env::var_os("PUSHER_SMOKE_MP4") {
        fs::copy(fixture, root.join("replay")).unwrap();
        let reply = client
            .enqueue(
                paths.project.to_str().unwrap(),
                paths.output.to_str().unwrap(),
            )
            .unwrap();
        let id = reply.strip_prefix("ok ").unwrap().parse().unwrap();
        let start = Instant::now();
        loop {
            let status = client.status(id).unwrap();
            if status == "ready" {
                break;
            }
            assert!(
                matches!(status.as_str(), "queued" | "rendering")
                    && start.elapsed() < Duration::from_secs(5),
                "{status}"
            );
            thread::sleep(delay);
        }
        let imported = media::import(&library, &paths.actual_output).unwrap();
        assert_eq!(
            fs::read(imported).unwrap(),
            fs::read(root.join("replay")).unwrap()
        );
        println!("PASS: fixture MP4 verified by daemon and reimported into library (no encoding).");
    }
    paths.cleanup();
    assert!(!paths.project.exists());
}
