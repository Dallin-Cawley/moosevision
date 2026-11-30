//! `moosevision doctor`: what this machine will use, and how fast it is.

use std::time::Instant;

use anyhow::Result;
use ort::value::TensorRef;

use crate::config::DoctorArgs;
use crate::gpu::{self, Provider};
use crate::labeler::{fingerprint, model_name};
use crate::models::{Manifest, make_session};

pub fn run(args: DoctorArgs) -> Result<u8> {
    println!("system      {} {}, moosevision {}", std::env::consts::OS, std::env::consts::ARCH, env!("CARGO_PKG_VERSION"));
    let built: Vec<&str> = [Provider::Cuda, Provider::MiGraphX, Provider::DirectML, Provider::OpenVino, Provider::Cpu]
        .into_iter()
        .filter(|p| p.compiled())
        .map(Provider::name)
        .collect();
    println!("engines     built in: {}", built.join(", "));
    let adapters = gpu::list_adapters();
    for a in &adapters {
        println!("gpu         {}: {a}{}", a.index, if a.software { " [software]" } else { "" });
    }
    let plan = match gpu::plan(&args.engine.providers, &args.engine.gpu, &adapters) {
        Ok(mut p) => {
            p.cache_dir = args.engine.openvino_cache.clone();
            p.precision = args.engine.openvino_precision.clone();
            p
        }
        Err(e) => {
            println!("will run on ERROR: {e}");
            return Ok(1);
        }
    };
    println!("will run on {}   (MOOSEVISION_GPU={})", plan.description, args.engine.gpu);

    let manifest = match Manifest::load(&args.engine.models) {
        Ok(m) => {
            println!("models      {}: {}, {}", args.engine.models.display(), m.megadetector.file, m.bioclip.file);
            println!("cache key   {} / {}", model_name(&m), fingerprint(&m, &args.label));
            Some(m)
        }
        Err(e) => {
            println!("models      MISSING: {e:#}");
            None
        }
    };

    let dir = std::env::temp_dir().join(format!("moosevision-doctor-{}", std::process::id()));
    std::fs::create_dir_all(&dir)?;
    std::fs::write(dir.join("a"), b"x")?;
    #[cfg(unix)]
    let ok = std::os::unix::fs::symlink(dir.join("a"), dir.join("b")).is_ok();
    #[cfg(windows)]
    let ok = std::os::windows::fs::symlink_file(dir.join("a"), dir.join("b")).is_ok();
    let _ = std::fs::remove_dir_all(&dir);
    println!(
        "links       {}",
        if ok { "symlinks" } else { "hard links (no symlink rights here; same result, no extra space when photos and output share a drive)" }
    );

    if let (true, Some(m)) = (args.benchmark, manifest) {
        println!("speed       MegaDetector, ms per image:");
        let env = crate::sort::ort_env()?;
        let mut plans = vec![plan.clone()];
        if plan.provider == Provider::DirectML {
            plans = adapters
                .iter()
                .filter(|a| !a.software)
                .filter_map(|a| gpu::plan(&["directml".into()], &a.index.to_string(), &adapters).ok())
                .collect();
        }
        let (h, w) = (704usize, 1280usize);
        let input = vec![0.5f32; 3 * h * w];
        for p in plans {
            let used = if p.device_id == plan.device_id && p.provider == plan.provider { "  <- used" } else { "" };
            let timing = (|| -> Result<(f64, String)> {
                let (mut session, desc) = make_session(&env, &args.engine.models.join(&m.megadetector.file), &p)?;
                let mut run = || -> Result<()> {
                    let t = TensorRef::from_array_view(([1usize, 3, h, w], input.as_slice()))?;
                    session.run(ort::inputs!["images" => t])?;
                    Ok(())
                };
                run()?;
                let start = Instant::now();
                for _ in 0..5 {
                    run()?;
                }
                Ok((start.elapsed().as_secs_f64() * 1000.0 / 5.0, desc))
            })();
            match timing {
                Ok((ms, desc)) => println!("            {ms:6.0}  {desc}{used}"),
                Err(e) => println!("              fail  {}: {e:#}", p.description),
            }
        }
    }
    Ok(0)
}
