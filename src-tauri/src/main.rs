// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    // The speech engines' threads. This sets environment variables, so it runs
    // first, before any other thread starts.
    //
    // Phonon's engine runs on one CPU thread. This also sets RAYON_NUM_THREADS,
    // which Pokka's engine reads, and one thread is too slow for Pokka.
    xn::set_num_threads(1);
    // On a Mac, and on Linux with slower and faster cores, Pokka's engine picks
    // the faster ones itself. Elsewhere, it may take every CPU, and then one busy
    // program makes it several times slower, so leave one CPU free. Its own limit
    // is 8 threads.
    std::env::remove_var("RAYON_NUM_THREADS");
    #[cfg(target_os = "linux")]
    let picks_cores = has_slower_cores(std::path::Path::new("/sys/devices"));
    #[cfg(not(target_os = "linux"))]
    let picks_cores = cfg!(target_os = "macos");
    if let (false, Ok(cpus)) = (picks_cores, std::thread::available_parallelism()) {
        let threads = (cpus.get() - 1).clamp(1, 8);
        std::env::set_var("RAYON_NUM_THREADS", threads.to_string());
    }

    #[cfg(target_os = "linux")]
    {
        // DMABUF renderer causes crashes on various GPU/display server configurations
        // See: https://github.com/tauri-apps/tauri/issues/9394
        std::env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "1");
    }

    parrot_app_lib::run()
}

/// Whether some CPUs are much slower than others, by the same signs and limit
/// (85%) that Pokka's engine uses. `devices` is `/sys/devices`.
#[cfg(target_os = "linux")]
fn has_slower_cores(devices: &std::path::Path) -> bool {
    // Intel's performance and efficiency cores.
    if devices.join("cpu_atom/cpus").exists() {
        return true;
    }
    // ARM processors report a capacity, and most others a frequency.
    ["cpu_capacity", "cpufreq/cpuinfo_max_freq"]
        .iter()
        .any(|file| {
            let speeds = (0..)
                .map(|cpu| devices.join(format!("system/cpu/cpu{cpu}")))
                .take_while(|cpu| cpu.exists())
                .filter_map(|cpu| std::fs::read_to_string(cpu.join(file)).ok())
                .filter_map(|speed| speed.trim().parse::<u64>().ok());
            let speeds: Vec<u64> = speeds.collect();
            match (speeds.iter().min(), speeds.iter().max()) {
                (Some(min), Some(max)) => min * 100 < max * 85,
                _ => false,
            }
        })
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::has_slower_cores;
    use std::fs;

    #[test]
    fn finds_slower_cores() {
        let root = std::env::temp_dir().join(format!("parrot-cores-{}", std::process::id()));
        let devices = |name: &str, file: &str, speeds: &[u64]| {
            let devices = root.join(name);
            for (cpu, speed) in speeds.iter().enumerate() {
                let path = devices.join(format!("system/cpu/cpu{cpu}")).join(file);
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(path, format!("{speed}\n")).unwrap();
            }
            devices
        };
        let equal = devices("equal", "cpufreq/cpuinfo_max_freq", &[4_700_000, 4_500_000]);
        let amd = devices("amd", "cpufreq/cpuinfo_max_freq", &[5_100_000, 3_300_000]);
        let arm = devices("arm", "cpu_capacity", &[522, 1024]);
        let intel = root.join("intel");
        fs::create_dir_all(intel.join("cpu_atom")).unwrap();
        fs::write(intel.join("cpu_atom/cpus"), "4-11\n").unwrap();

        let found = [&equal, &root, &amd, &arm, &intel].map(|devices| has_slower_cores(devices));
        fs::remove_dir_all(&root).unwrap();
        assert_eq!(found, [false, false, true, true, true]);
    }
}
