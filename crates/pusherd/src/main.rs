mod agent;
mod backup;
mod stop;
mod agent_commands;
mod agent_video;
mod alerts;
mod campaigns;
mod codex_images;
mod experiments;
mod earshot;
mod export;
mod music;
mod catalog;
mod fish;
mod compose;
mod control;
mod diagnostics;
mod flow;
mod http;
mod hyperframes;
mod instagram;
mod library;
mod media_server;
mod metrics;
mod net;
mod notify;
#[cfg(test)]
mod networks_tests;
mod planner;
#[cfg(test)]
mod probe_tests;
mod publish;
mod repeat;
mod runner;
mod scheduler;
mod still;
mod storage;
mod store;
mod tiktok;
mod tiktok_photo;
mod variant_audio;
mod worker;
mod youtube;
mod youtube_media;

use hyperframes::HyperFramesRenderer;
use std::process::ExitCode;
use std::sync::{Arc, Mutex};
use std::time::Duration;

fn copy_database(dir: &std::path::Path) {
    match backup::copy_if_due(dir, scheduler::unix_now(), backup::build_time()) {
        Ok(Some(path)) => println!("pusherd: database copied to {}", path.display()),
        Ok(None) => {}
        Err(e) => eprintln!("pusherd: {e}"),
    }
}

fn main() -> ExitCode {
    if let Some(status) = diagnostics::flags() {
        return status;
    }
    let dir = pusher_core::paths::data_dir();
    if let Err(e) = std::fs::create_dir_all(&dir) {
        eprintln!("pusherd: cannot create {}: {e}", dir.display());
        return ExitCode::FAILURE;
    }
    // Only the owner may migrate or recover this store. Keep the lock for
    // the process lifetime, including if the socket is accidentally removed.
    let _owner = match std::fs::File::open(&dir).and_then(|directory| {
        directory.try_lock()?;
        Ok(directory)
    }) {
        Ok(owner) => owner,
        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
            eprintln!("pusherd: already running ({})", dir.display());
            return ExitCode::FAILURE;
        }
        Err(e) => {
            eprintln!("pusherd: cannot lock {}: {e}", dir.display());
            return ExitCode::FAILURE;
        }
    };
    let socket = dir.join("pusherd.sock");
    let listener = match control::bind(&socket) {
        Ok(l) => l,
        Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => {
            eprintln!("pusherd: already running ({})", socket.display());
            return ExitCode::FAILURE;
        }
        Err(e) => {
            eprintln!("pusherd: cannot bind {}: {e}", socket.display());
            return ExitCode::FAILURE;
        }
    };
    let cli = diagnostics::renderer();

    flow::set_data_dir(dir.clone());
    flow::set_hyperframes_cli(cli.clone());
    // Before the store opens: opening may migrate it. A failed copy is no reason to stop.
    copy_database(&dir);
    let store = match store::Store::open(&dir.join("pusher.db")) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("pusherd: cannot open job store: {e}");
            return ExitCode::FAILURE;
        }
    };
    match store.recover_interrupted() {
        Ok(n) if n > 0 => println!("pusherd: requeued {n} interrupted job(s)"),
        Ok(_) => {}
        Err(e) => {
            eprintln!("pusherd: recovery failed: {e}");
            return ExitCode::FAILURE;
        }
    }
    match store.fail_interrupted_publishes(scheduler::unix_now()) {
        Ok(n) if n > 0 => {
            println!("pusherd: marked {n} interrupted publish attempt(s) as failed");
            notify::interrupted(&store);
        }
        Ok(_) => {}
        Err(e) => {
            eprintln!("pusherd: publish recovery failed: {e}");
            return ExitCode::FAILURE;
        }
    }
    match store.recover_ai(scheduler::unix_now()) {
        Ok(n) if n > 0 => println!("pusherd: marked {n} interrupted AI job(s) as failed"),
        Ok(_) => {}
        Err(e) => {
            eprintln!("pusherd: AI recovery failed: {e}");
            return ExitCode::FAILURE;
        }
    }
    let store = Arc::new(Mutex::new(store));
    {
        // Keep linked TikTok accounts' tokens fresh and their numbers current.
        let store_for_publish = store.clone();
        let store = store.clone();
        std::thread::spawn(move || tiktok::run_maintenance(store));
        // Follow up posts TikTok already has the file for (also after a restart).
        let resume = store_for_publish.clone();
        std::thread::spawn(move || loop {
            publish::resume_processing(&resume);
            std::thread::sleep(std::time::Duration::from_secs(60));
        });
    }

    {
        let store = store.clone();
        std::thread::spawn(move || control::serve(listener, store));
    }

    {
        let dir = dir.clone();
        std::thread::spawn(move || loop {
            std::thread::sleep(Duration::from_secs(3600));
            copy_database(&dir);
        });
    }
    notify::enable_from_env();

    println!("pusherd {} ready, data in {}", env!("CARGO_PKG_VERSION"), dir.display());
    // Keep one serial render worker, but never put the clock behind Chrome.
    let queue = store.clone();
    let worker = std::thread::spawn(move || {
        let renderer = HyperFramesRenderer::new(cli);
        loop {
            match worker::run_next(&queue, &renderer) {
                Ok(Some(id)) => println!("pusherd: job {id} finished"),
                Ok(None) => std::thread::sleep(Duration::from_secs(1)),
                Err(e) => {
                    eprintln!("pusherd: store error: {e}");
                    std::thread::sleep(Duration::from_secs(5));
                }
            }
        }
    });
    loop {
        if worker.is_finished() {
            eprintln!("pusherd: render worker stopped unexpectedly; restart to recover the queue");
            return ExitCode::FAILURE;
        }
        match scheduler::tick(&store, scheduler::unix_now(), pusher_core::slots::DEFAULT_LEAD_SECS) {
            Ok(p) if p.started + p.missed + p.synced + p.published > 0 => println!(
                "pusherd: slots: {} started, {} missed, {} updated, {} publishing",
                p.started, p.missed, p.synced, p.published
            ),
            Ok(_) => {}
            Err(e) => eprintln!("pusherd: scheduler error: {e}"),
        }
        std::thread::sleep(Duration::from_secs(1));
    }
}
