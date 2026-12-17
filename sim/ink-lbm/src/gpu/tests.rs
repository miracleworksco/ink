use super::*;

/// A device runs one thread's work at a time: a thread asking while
/// another has the turn waits until it passes, those waiting get it in
/// the order they asked, and a thread asking again while it has it goes
/// on at once (a refined flow's levels).
#[test]
fn a_device_runs_one_threads_work_at_a_time_in_the_order_asked() {
    let turn = Arc::new(Turn::default());
    turn.take();
    turn.take();
    let ran = Arc::new(std::sync::Mutex::new(vec![]));
    // (k waiting, or one ran: the turn did not hold it)
    let waiting = |k: usize| turn.state.lock().unwrap().1.len() == k || !ran.lock().unwrap().is_empty();
    let threads: Vec<_> = (0..3)
        .map(|k| {
            let (t, r) = (turn.clone(), ran.clone());
            let h = std::thread::spawn(move || {
                t.take();
                r.lock().unwrap().push(k);
                t.pass();
            });
            while !waiting(k + 1) {
                std::thread::yield_now();
            }
            h
        })
        .collect();
    assert!(ran.lock().unwrap().is_empty(), "a thread ran while another had the turn");
    turn.pass();
    for h in threads {
        h.join().unwrap();
    }
    assert_eq!(*ran.lock().unwrap(), [0, 1, 2]);
    assert!(!turn.mine() && turn.state.lock().unwrap().0.is_none(), "the turn was not passed on");
}

/// Processes take turns on a GPU as threads do, whatever each one's
/// TMPDIR: three processes of two threads each, each with a temporary
/// directory of its own, each thread taking a turn (named for no GPU, so
/// a GPU's runs go on beside it) 200 times, find no other holding it,
/// and all end. Each process gets turns while the others still want
/// them. Once by the lock a GPU with a PCI address has (the kernel's
/// directory for the device: here the host bridge's, 0000:00:00.0, no
/// GPU's), once by the lock file one without has.
#[test]
fn processes_take_turns_on_a_gpu() {
    const CHILD: &str = "INK_LBM_TURN_TEST";
    const BUS: &str = "INK_LBM_TURN_TEST_BUS";
    const ROUNDS: usize = 200;
    if let Ok(dir) = std::env::var(CHILD) {
        let dir = std::path::PathBuf::from(dir);
        let turn = Arc::new(Turn { across: lock_file(&std::env::var(BUS).unwrap(), dir.file_name().unwrap().to_str().unwrap()), ..Turn::default() });
        assert!(turn.across.is_some(), "no lock file");
        let me = std::process::id();
        let threads: Vec<_> = (0..2)
            .map(|t| {
                let (turn, dir) = (turn.clone(), dir.clone());
                std::thread::spawn(move || {
                    let holder = dir.join("holder");
                    for _ in 0..ROUNDS {
                        turn.take();
                        // (a thread failing with the turn would hold its process's other)
                        let fail = |why: String| {
                            eprintln!("{why}");
                            std::process::exit(2)
                        };
                        let was = std::fs::read_to_string(&holder).unwrap_or_default();
                        if !was.is_empty() {
                            fail(format!("{me}/{t} took the turn {was} had"));
                        }
                        std::fs::write(&holder, format!("{me}/{t}")).unwrap();
                        std::thread::sleep(std::time::Duration::from_micros(50));
                        let is = std::fs::read_to_string(&holder).unwrap_or_default();
                        if is != format!("{me}/{t}") {
                            fail(format!("{is} took the turn {me}/{t} had"));
                        }
                        std::fs::write(&holder, "").unwrap();
                        let mut log = std::fs::OpenOptions::new().append(true).create(true).open(dir.join("log")).unwrap();
                        std::io::Write::write_all(&mut log, format!("{me}\n").as_bytes()).unwrap();
                        turn.pass();
                    }
                })
            })
            .collect();
        for h in threads {
            h.join().unwrap();
        }
        return;
    }
    let bridge = "0000:00:00.0";
    let sysfs = cfg!(target_os = "linux") && std::path::Path::new("/sys/bus/pci/devices").join(bridge).is_dir();
    for bus in [bridge, ""].into_iter().filter(|b| b.is_empty() || sysfs) {
        let key = format!("ink-lbm-turn-test-{}", std::process::id());
        let dir = std::env::temp_dir().join(&key);
        let file = std::path::Path::new("/tmp").join(format!("ink-flow-gpu-{key}.lock"));
        // (the lock is the device's directory where it has one, else the file)
        assert_eq!(lock_file(bus, &key).map(|f| f.metadata().unwrap().is_dir()), Some(!bus.is_empty()), "{bus}");
        assert_eq!(file.exists(), bus.is_empty());
        let exe = std::env::current_exe().unwrap();
        let mut kids: Vec<_> = (0..3)
            .map(|k| {
                let tmp = dir.join(format!("tmp-{k}"));
                std::fs::create_dir_all(&tmp).unwrap();
                std::process::Command::new(&exe)
                    .args(["--exact", "gpu::tests::processes_take_turns_on_a_gpu", "--test-threads=1", "-q"])
                    .env(CHILD, &dir)
                    .env(BUS, bus)
                    .env("TMPDIR", &tmp)
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::piped())
                    .spawn()
                    .unwrap()
            })
            .collect();
        // (a turn never passed would hold the others forever)
        let until = std::time::Instant::now() + std::time::Duration::from_secs(60);
        let mut failed = vec![];
        for k in &mut kids {
            let st = loop {
                if let Some(st) = k.try_wait().unwrap() {
                    break Some(st);
                }
                if std::time::Instant::now() > until {
                    break None;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            };
            if st.is_none() {
                let _ = k.kill();
            }
            if st.is_none_or(|s| !s.success()) {
                let mut e = String::new();
                let _ = std::io::Read::read_to_string(k.stderr.as_mut().unwrap(), &mut e);
                failed.push(format!("{st:?}: {e}"));
            }
        }
        let log = std::fs::read_to_string(dir.join("log")).unwrap_or_default();
        let theirs: Vec<_> = (0..3).flat_map(|k| std::fs::read_dir(dir.join(format!("tmp-{k}"))).unwrap().flatten().map(|f| f.path())).collect();
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_file(&file);
        assert!(failed.is_empty(), "{bus}: {failed:?}");
        assert!(theirs.is_empty(), "a lock in a process's own temporary directory: {theirs:?}");
        let order: Vec<&str> = log.lines().collect();
        assert_eq!(order.len(), 3 * 2 * ROUNDS);
        // each process had turns before the last other one finished
        let last: Vec<usize> = kids.iter().map(|k| order.iter().rposition(|p| *p == k.id().to_string()).unwrap()).collect();
        let first: Vec<usize> = kids.iter().map(|k| order.iter().position(|p| *p == k.id().to_string()).unwrap()).collect();
        let switches = order.windows(2).filter(|w| w[0] != w[1]).count();
        eprintln!("{}: turns passed between processes {switches} times in {}", if bus.is_empty() { "a lock file" } else { bus }, order.len());
        assert!(first.iter().all(|f| last.iter().filter(|l| *l > f).count() >= 2), "{bus}: a process waited for the others to finish: first {first:?}, last {last:?}");
    }
}

/// A thread told not to wait for another process's turn goes on without
/// it at once, and says so; a turn that is free it takes; and one that
/// waits has it when the other passes it, not before. (The other
/// process is a second opening of the lock: a lock is its opening's,
/// whichever process holds that.)
#[test]
fn a_thread_told_not_to_wait_goes_on_without_another_processes_turn() {
    let key = format!("ink-lbm-wait-test-{}", std::process::id());
    let open = || Arc::new(Turn { across: lock_file("", &key), ..Turn::default() });
    let (ours, theirs) = (open(), open());
    let _ = std::fs::remove_file(std::path::Path::new("/tmp").join(format!("ink-flow-gpu-{key}.lock")));
    let has = |t: &Turn| matches!(t.across.as_ref().unwrap().try_lock(), Err(std::fs::TryLockError::WouldBlock));
    theirs.take();
    // (did it wait, the other's lock is undone in 20 s, and the time below fails)
    let other = theirs.clone();
    let (ended, end) = std::sync::mpsc::channel::<()>();
    let undoing = std::thread::spawn(move || {
        if end.recv_timeout(std::time::Duration::from_secs(20)).is_err() {
            let _ = other.across.as_ref().unwrap().unlock();
        }
    });
    assert!(wait_for_turns(false) && !beside());
    let from = std::time::Instant::now();
    ours.take();
    let took = from.elapsed();
    let _ = ended.send(());
    undoing.join().unwrap();
    assert!(took < std::time::Duration::from_secs(10), "waited {took:?}");
    assert!(beside() && !beside(), "going on without the turn was not said");
    assert!(ours.mine() && has(&ours), "the other process's turn was taken from it");
    ours.pass();
    // free: taken, and the other process finds it so
    theirs.pass();
    ours.take();
    assert!(!beside() && has(&theirs), "a free turn was not taken");
    // waiting: had when it is passed
    assert!(!wait_for_turns(true));
    let (other, from) = (theirs.clone(), std::time::Instant::now());
    let waiting = std::thread::spawn(move || {
        other.take();
        let took = from.elapsed();
        other.pass();
        (took, beside())
    });
    let held = std::time::Duration::from_millis(150);
    std::thread::sleep(held);
    ours.pass();
    let (took, went_on) = waiting.join().unwrap();
    assert!(took >= held && !went_on, "a turn was had {took:?} in, {held:?} before it was passed");
}

/// A non-blocking (`wait_for_turns(false)`) caller waits through a brief
/// turn (under `NO_WAIT_GRACE`) and takes it cleanly without colliding.
#[test]
fn a_brief_turn_is_waited_out_even_without_blocking() {
    let key = format!("ink-lbm-grace-test-{}", std::process::id());
    let open = || Arc::new(Turn { across: lock_file("", &key), ..Turn::default() });
    let (ours, theirs) = (open(), open());
    let _ = std::fs::remove_file(std::path::Path::new("/tmp").join(format!("ink-flow-gpu-{key}.lock")));
    let (locked_tx, locked_rx) = std::sync::mpsc::channel::<()>();
    let holder = theirs.clone();
    let releaser = std::thread::spawn(move || {
        holder.take();
        let _ = locked_tx.send(());
        std::thread::sleep(std::time::Duration::from_millis(15));
        holder.pass();
    });
    locked_rx.recv().unwrap();
    let prev = wait_for_turns(false);
    let _ = beside();
    ours.take();
    let collided = beside();
    ours.pass();
    wait_for_turns(prev);
    releaser.join().unwrap();
    assert!(!collided, "a 15ms turn should be acquired cleanly within NO_WAIT_GRACE without colliding");
}

/// Re-registering `end` via `refresh_end_at_exit` places it above exit
/// handlers registered later (as `libnvidia-gpucomp` does while stepping),
/// flushing stdout and skipping those late handlers on normal exit.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
#[test]
fn nvidia_exit_handler_refresh_preempts_late_handlers() {
    const CHILD: &str = "INK_LBM_EXIT_REFRESH_CHILD";
    if let Ok(marker) = std::env::var(CHILD) {
        unsafe extern "C" {
            fn atexit(f: extern "C" fn()) -> std::ffi::c_int;
        }
        static MARKER: std::sync::OnceLock<String> = std::sync::OnceLock::new();
        let _ = MARKER.set(marker);
        extern "C" fn late_handler() {
            if let Some(p) = MARKER.get() {
                let _ = std::fs::write(p, "late handler ran");
            }
        }
        refresh_end_at_exit();
        // Simulate a late NVIDIA compiler handler registered after the first pipeline.
        assert_eq!(unsafe { atexit(late_handler) }, 0);
        // Refreshing on drop/new pipeline pushes `end` back to the top of the LIFO stack.
        refresh_end_at_exit();
        println!("flushed-ok");
        return;
    }
    let marker = std::env::temp_dir().join(format!("ink-lbm-exit-canary-{}", std::process::id()));
    let _ = std::fs::remove_file(&marker);
    let exe = std::env::current_exe().unwrap();
    let out =
        std::process::Command::new(&exe).args(["--exact", "gpu::tests::nvidia_exit_handler_refresh_preempts_late_handlers", "--nocapture"]).env(CHILD, &marker).output().unwrap();
    let ran_late = marker.exists();
    let _ = std::fs::remove_file(&marker);
    assert!(out.status.success(), "child failed: {:?} {}", out.status, String::from_utf8_lossy(&out.stderr));
    assert!(String::from_utf8_lossy(&out.stdout).contains("flushed-ok"), "stdout not flushed: {}", String::from_utf8_lossy(&out.stdout));
    assert!(!ran_late, "late exit handler ran despite refresh_end_at_exit");
}

/// A GPU's lock file is a regular file of that name in /tmp: not what a
/// symbolic link there points at (another's file, locked by this), and
/// not a pipe (opening one waited for its other end forever).
#[cfg(unix)]
#[test]
fn a_gpus_lock_file_is_no_link_and_no_pipe() {
    let key = format!("ink-lbm-file-test-{}", std::process::id());
    let path = std::path::Path::new("/tmp").join(format!("ink-flow-gpu-{key}.lock"));
    let target = std::env::temp_dir().join(format!("{key}-target"));
    std::fs::write(&target, "").unwrap();
    std::os::unix::fs::symlink(&target, &path).unwrap();
    let link = lock_file("", &key).is_some();
    std::fs::remove_file(&path).unwrap();
    std::fs::remove_file(&target).unwrap();
    let name = std::ffi::CString::new(path.to_str().unwrap()).unwrap();
    // SAFETY: a path that is a C string
    assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
    let pipe = lock_file("", &key).is_some();
    std::fs::remove_file(&path).unwrap();
    let made = lock_file("", &key).is_some_and(|f| f.metadata().unwrap().is_file());
    // (and one that is there is opened as it is)
    let again = lock_file("", &key).is_some();
    std::fs::remove_file(&path).unwrap();
    assert!(!link && !pipe && made && again, "a link {link}, a pipe {pipe}, made {made}, opened again {again}");
    // a PCI address that is no device's, or no address, falls to the file's name
    #[cfg(target_os = "linux")]
    for bus in ["ffff:ff:1f.7", "../../../tmp", "0000:00:00.0/.."] {
        assert!(lock_file(bus, &key).is_some_and(|f| f.metadata().unwrap().is_file()), "{bus}");
        std::fs::remove_file(&path).unwrap();
    }
}

/// Records split into as many arrays as their count needs: none past a
/// binding's limit, at a GPU's 2 GiB with as many records as cells (2^29
/// of each: 36 GB of populations, past any card) and at lavapipe's
/// 128 MiB. They were one buffer of 80 bytes each, past 2 GiB beyond
/// 26.8M records, a grid that fits a 24 GB card.
/// On a GB300 beside an RTX PRO 2000 the driver lists both; a
/// program not named in its application profile sees only the RTX PRO
/// (and lavapipe), and is told of the GB300; one named sees only the
/// GB300, and is told nothing.
/// Lavapipe takes two threads a CPU, at most Mesa's 32.
#[test]
fn lavapipe_takes_two_threads_a_cpu() {
    assert_eq!([0, 1, 6, 16, 64].map(lavapipe_thread_count), [1, 2, 12, 32, 32]);
}

#[test]
fn a_gpu_the_driver_hides_is_named() {
    let gpus = [("Model: \t\t NVIDIA RTX PRO 2000 Blackwell\nIRQ: 317\n", false), ("Model: \t\t NVIDIA GB300\nIRQ: 318\n", true)].map(|(t, a)| (t.to_string(), a));
    let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    assert_eq!(unseen(&gpus, &s(&["NVIDIA RTX PRO 2000 Blackwell", "llvmpipe (LLVM 20.1.2, 128 bits)"])), s(&["NVIDIA GB300"]));
    assert!(unseen(&gpus, &s(&["NVIDIA GB300", "llvmpipe (LLVM 20.1.2, 128 bits)"])).is_empty());
    let two = [gpus[1].clone(), gpus[1].clone()];
    assert_eq!(unseen(&two, &s(&["NVIDIA GB300"])), s(&["NVIDIA GB300"]), "a second of a model, unseen, is named");
}

#[test]
fn every_buffer_binds_whole() {
    for (limit, n) in [((1u64 << 31) - 4, (1usize << 29) - 1), (1 << 27, 1 << 25)] {
        let p = plan(n, n, n, 64, (3, 0), n, limit, None).unwrap();
        assert!(p.buffers.iter().all(|(_, b)| *b <= limit));
        assert!(p.chunks * p.rec_chunk >= n);
    }
    assert!(plan(1 << 26, 0, 0, 0, (0, 0), 256, 1 << 27, None).is_err(), "a grid past the limit is refused");
}

/// The step binds what every adapter allows, to 3 M cells: a population
/// set's arrays share buffers. An array a buffer, it bound 90 storage
/// buffers, where wgpu gives Mesa's lavapipe 48 (it fits them under the
/// driver's maxFragmentCombinedOutputResources) at 128 MiB a binding,
/// and Metal 29 buffers a stage, the uniform among them, at its
/// maxBufferLength a binding, 256 MiB on the least of its GPUs: every
/// flow on a CPU was refused. (Each device's own pair: lavapipe's size
/// with Metal's count, which no device has, refused 3 M cells once the
/// populations took their low parts, `shader::LO`.)
#[test]
fn interleave_cpu_workgroups_keeps_groups_homogeneous_and_balanced() {
    let wg = shader::CPU_WG as usize;
    let bulk: Vec<u32> = (0..1000).collect();
    let recs: Vec<u32> = (10_000..10_200).collect();
    let out = interleave_cpu_workgroups(&bulk, &recs, wg);
    assert_eq!(out.len() % wg, 0);
    let expected_groups = bulk.len().div_ceil(wg) + recs.len().div_ceil(wg);
    assert_eq!(out.len() / wg, expected_groups);
    let mut seen_bulk = vec![];
    let mut seen_recs = vec![];
    let mut group_kinds = vec![];
    for g in out.chunks_exact(wg) {
        let active: Vec<u32> = g.iter().copied().filter(|&v| v != u32::MAX).collect();
        assert!(!active.is_empty());
        let is_rec = active[0] >= 10_000;
        assert!(active.iter().all(|&v| (v >= 10_000) == is_rec), "workgroup mixed bulk and record cells");
        group_kinds.push(is_rec);
        if is_rec {
            seen_recs.extend(active);
        } else {
            seen_bulk.extend(active);
        }
    }
    assert_eq!(seen_bulk, bulk);
    assert_eq!(seen_recs, recs);
    // Record workgroups are spread across the dispatch rather than bunched at one end.
    let first_half_recs = group_kinds[..expected_groups / 2].iter().filter(|&&r| r).count();
    let second_half_recs = group_kinds[expected_groups / 2..].iter().filter(|&&r| r).count();
    assert!((first_half_recs as isize - second_half_recs as isize).abs() <= 1, "unbalanced record spread: {group_kinds:?}");
}

#[test]
fn the_step_binds_what_lavapipe_and_metal_allow() {
    for (name, size, most_allowed) in [("lavapipe", 1u64 << 27, 48), ("Metal", 1 << 28, 29)] {
        for n in [1000, 1 << 20, 3 << 20] {
            let p = plan(n, n / 10, n / 10, 4, (2, n / 20), n, size, None).unwrap();
            let most = bindings(p.chunks, p.sets);
            eprintln!("{name}, {n} cells: {} buffers a set, the step binds {most} storage buffers", p.sets.buffers());
            assert!(most < most_allowed, "{n} cells: the step binds {most} storage buffers and a uniform, {name} {most_allowed}");
            let g = shader::Grid {
                forced: true,
                codes: vec![],
                moving: [true; 6],
                rec_chunk: p.rec_chunk,
                chunks: p.chunks,
                sources: true,
                gain: true,
                held: false,
                layer: true,
                wall_moving: true,
                classes: vec![shader::Class::ALL],
                sets: p.sets,
            };
            let all_storage = shader::step(&g, shader::Part::All).bindings.iter().filter(|b| b.1 != "uniform").count() as u32;
            assert!(all_storage <= most, "Part::All binds {all_storage} storage buffers, more than Part::Records ({most})");
        }
    }
}

/// A set's arrays lie whole in its buffers, none past a binding's
/// limit, each array's place its own.
#[test]
fn population_arrays_lie_whole_in_their_buffers() {
    for (limit, n) in [((1u64 << 31) - 4, 20_000_000), (1 << 27, 3 << 20), (1 << 27, 1 << 25), (1 << 40, 1 << 30)] {
        let p = plan(n, 0, 0, 0, (0, 0), 256, limit, None).unwrap();
        let k = p.sets;
        let mut seen = std::collections::HashSet::new();
        for i in 0..shader::SET {
            let (b, at) = k.at(i);
            let bytes = p.buffers.iter().find(|x| x.0 == format!("s0.{b}")).unwrap().1;
            assert!(4 * (at + n) as u64 <= bytes && bytes <= limit, "array {i} at {at} of buffer {b} ({bytes} bytes)");
            assert!((at + n) as u64 <= 1 << 32, "array {i} past a u32 index");
            assert!(seen.insert((b, at)));
        }
        assert_eq!(p.buffers.iter().filter(|x| x.0.starts_with("s0.")).count(), k.buffers());
    }
}
