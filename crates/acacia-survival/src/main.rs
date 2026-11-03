//! `acacia-survival run --stages fresh,iron [--seed random|<n>] [--until <milestone>] [--ticks N]
//! [--difficulty normal] [--parallel K]`: one lockstep server and one player per stage, played in
//! parallel, then a summary. Exit code 0 only if every stage reached its milestone (docs/survival.md).

use std::sync::{Arc, Mutex};

use acacia_survival::session::{self, SessionOptions, SessionResult};
use acacia_survival::stages::{STAGES, stage};

fn usage() -> ! {
    eprintln!("usage: acacia-survival run --stages <{}> [--seed random|<n>] [--until <milestone>] [--ticks N] [--difficulty peaceful|easy|normal|hard] [--parallel K] [--repeat N]", STAGES.iter().map(|s| s.id).collect::<Vec<_>>().join(","));
    std::process::exit(2)
}

fn main() {
    tracing_subscriber::fmt().with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "warn".into())).init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) != Some("run") {
        usage();
    }
    let mut stages = vec!["fresh".to_owned()];
    let mut seed: Option<i64> = None;
    let mut until: Option<String> = None;
    let mut ticks = 400_000u64;
    let mut difficulty = "normal".to_owned();
    let mut parallel = 4usize;
    let mut repeat = 1usize;
    let mut it = args.iter().skip(1);
    while let Some(a) = it.next() {
        let mut value = || it.next().cloned().unwrap_or_else(|| usage());
        match a.as_str() {
            "--stages" => stages = value().split(',').map(str::to_owned).collect(),
            "--seed" => seed = match value().as_str() { "random" => None, v => Some(v.parse().unwrap_or_else(|_| usage())) },
            "--until" => until = Some(value()),
            "--ticks" => ticks = value().parse().unwrap_or_else(|_| usage()),
            "--difficulty" => difficulty = value(),
            "--parallel" => parallel = value().parse().unwrap_or_else(|_| usage()),
            "--repeat" => repeat = value().parse().unwrap_or_else(|_| usage()),
            _ => usage(),
        }
    }
    let mut jobs = Vec::new();
    for round in 0..repeat {
        for id in &stages {
            let s = stage(id).unwrap_or_else(|| usage());
            let seed = seed.map_or_else(random_seed, |s| s + round as i64);
            jobs.push(SessionOptions { stage: s, seed, until: until.clone().unwrap_or_else(|| s.until.to_owned()), max_ticks: ticks, difficulty: difficulty.clone() });
        }
    }
    let jobs = Arc::new(Mutex::new(jobs));
    let results = Arc::new(Mutex::new(Vec::<SessionResult>::new()));
    let workers: Vec<_> = (0..parallel.max(1))
        .map(|_| {
            let (jobs, results) = (jobs.clone(), results.clone());
            // A deep stack: the plans nest futures deep (a house's walls, the stone for them, the mine that
            // gives it, its staircase), and the default two megabytes overflowed at the first stair.
            std::thread::Builder::new().stack_size(128 << 20).spawn(move || {
                let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("runtime");
                loop {
                    let Some(job) = jobs.lock().expect("jobs").pop() else { break };
                    let result = runtime.block_on(session::run(job));
                    results.lock().expect("results").push(result);
                }
            })
            .expect("a session thread")
        })
        .collect();
    for w in workers {
        let _ = w.join();
    }
    let results = results.lock().expect("results");
    println!();
    println!("{:<10} {:>20} {:<9} {:<12} {:>7} {:>8}  milestones", "stage", "seed", "until", "outcome", "deaths", "wall");
    let mut failed = 0;
    for r in results.iter() {
        let outcome = if let Some(e) = &r.error { format!("error: {e}") } else { format!("{:?}", r.outcome) };
        if !r.passed() {
            failed += 1;
        }
        let milestones = r.milestones.iter().map(|(m, t, _)| format!("{m} {t}")).collect::<Vec<_>>().join(", ");
        println!("{:<10} {:>20} {:<9} {:<12} {:>7} {:>7.0}s  {milestones}", r.stage, r.seed, r.until, outcome, r.deaths, r.wall_secs);
        println!("           {}", r.dir.display());
    }
    println!("{}", if failed == 0 { "PASS".to_owned() } else { format!("FAIL: {failed} of {} sessions", results.len()) });
    std::process::exit(i32::from(failed > 0));
}

fn random_seed() -> i64 {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let mut x = (nanos as u64) ^ (std::thread::current().id().as_u64_hash() << 17);
    x ^= x >> 33;
    x = x.wrapping_mul(0xff51_afd7_ed55_8ccd);
    x ^= x >> 33;
    (x >> 1) as i64 % 1_000_000_000
}

trait ThreadIdHash {
    fn as_u64_hash(&self) -> u64;
}

impl ThreadIdHash for std::thread::ThreadId {
    fn as_u64_hash(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.hash(&mut h);
        h.finish()
    }
}
