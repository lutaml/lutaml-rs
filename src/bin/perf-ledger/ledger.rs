//! Perf ledger wire format, environment metadata and hashing helpers.

use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

pub const LEDGER_SCHEMA: &str = "lutaml-rs-perf-ledger-v1";
pub const HARNESS_VERSION: &str = "1";

pub fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

pub fn sha256_tagged(bytes: &[u8]) -> String {
    format!("sha256:{}", sha256_hex(bytes))
}

fn command_line(program: &str, args: &[&str], cwd: Option<&Path>) -> Option<String> {
    let mut command = Command::new(program);
    command.args(args);
    if let Some(dir) = cwd {
        command.current_dir(dir);
    }
    let output = command.output().ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8(output.stdout).ok()?;
    let line = text.lines().next()?.trim();
    (!line.is_empty()).then(|| line.to_string())
}

fn cpu_model() -> String {
    #[cfg(target_os = "linux")]
    {
        if let Ok(text) = std::fs::read_to_string("/proc/cpuinfo") {
            for line in text.lines() {
                if let Some(rest) = line.strip_prefix("model name") {
                    if let Some((_, value)) = rest.split_once(':') {
                        let value = value.trim();
                        if !value.is_empty() {
                            return value.to_string();
                        }
                    }
                }
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        if let Some(value) = command_line("sysctl", &["-n", "machdep.cpu.brand_string"], None) {
            return value;
        }
    }
    if let Ok(value) = std::env::var("PROCESSOR_IDENTIFIER") {
        if !value.trim().is_empty() {
            return value;
        }
    }
    "unknown".to_string()
}

fn enabled_features() -> Vec<String> {
    let mut features = Vec::new();
    if cfg!(feature = "generator") {
        features.push("generator".to_string());
    }
    if cfg!(feature = "grammar") {
        features.push("grammar".to_string());
    }
    if cfg!(feature = "runtime") {
        features.push("runtime".to_string());
    }
    if cfg!(feature = "toml") {
        features.push("toml".to_string());
    }
    if cfg!(feature = "wasm") {
        features.push("wasm".to_string());
    }
    if cfg!(feature = "xml") {
        features.push("xml".to_string());
    }
    features
}

fn generated_at() -> String {
    if let Some(stamp) = command_line("date", &["-u", "+%Y-%m-%dT%H:%M:%SZ"], None) {
        return stamp;
    }
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or(0);
    format!("unix:{seconds}")
}

#[derive(Clone, Debug, Serialize)]
pub struct EnvironmentInfo {
    pub os: String,
    pub arch: String,
    pub family: String,
    pub cpu_model: String,
    pub cpu_count: usize,
    pub rustc: String,
    pub cargo_profile: String,
    pub features: Vec<String>,
    pub git_revision: String,
}

impl EnvironmentInfo {
    pub fn detect() -> Self {
        let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
        Self {
            os: std::env::consts::OS.to_string(),
            arch: std::env::consts::ARCH.to_string(),
            family: std::env::consts::FAMILY.to_string(),
            cpu_model: cpu_model(),
            cpu_count: std::thread::available_parallelism()
                .map(|count| count.get())
                .unwrap_or(0),
            rustc: command_line("rustc", &["--version"], None)
                .unwrap_or_else(|| "unknown".to_string()),
            cargo_profile: if cfg!(debug_assertions) {
                "debug".to_string()
            } else {
                "release".to_string()
            },
            features: enabled_features(),
            git_revision: command_line(
                "git",
                &["rev-parse", "--short", "HEAD"],
                Some(manifest_dir),
            )
            .unwrap_or_else(|| "unknown".to_string()),
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct FixtureRecord {
    pub path: String,
    pub bytes: usize,
    pub sha256: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct WorkloadRecord {
    pub unit: &'static str,
    pub group: String,
    pub lane: String,
    pub description: String,
    pub iterations: usize,
    pub warmup: usize,
    pub wall_ns_min: u64,
    pub wall_ns_median: u64,
    pub wall_ns_mean: f64,
    pub wall_ns_max: u64,
    pub alloc_count: u64,
    pub alloc_bytes: u64,
    pub peak_live_bytes: u64,
    pub output_sha256: String,
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct RunOptions {
    pub iterations: usize,
    pub warmup: usize,
}

#[derive(Clone, Debug, Serialize)]
pub struct Ledger {
    pub schema: &'static str,
    pub harness_version: &'static str,
    pub generated_at: String,
    pub environment: EnvironmentInfo,
    pub options: RunOptions,
    pub fixtures: BTreeMap<String, FixtureRecord>,
    pub workloads: BTreeMap<String, WorkloadRecord>,
}

impl Ledger {
    pub fn new(
        options: RunOptions,
        fixtures: BTreeMap<String, FixtureRecord>,
        workloads: BTreeMap<String, WorkloadRecord>,
    ) -> Self {
        Self {
            schema: LEDGER_SCHEMA,
            harness_version: HARNESS_VERSION,
            generated_at: generated_at(),
            environment: EnvironmentInfo::detect(),
            options,
            fixtures,
            workloads,
        }
    }

    pub fn to_json_pretty(&self) -> String {
        let mut text = serde_json::to_string_pretty(self)
            .expect("ledger serialization cannot fail for plain data");
        text.push('\n');
        text
    }

    pub fn to_table(&self) -> String {
        let mut out = String::new();
        out.push_str(&format!(
            "perf-ledger {}  os={} arch={} rustc={} profile={} features={}\n",
            self.harness_version,
            self.environment.os,
            self.environment.arch,
            self.environment.rustc,
            self.environment.cargo_profile,
            self.environment.features.join("+"),
        ));
        out.push_str(&format!(
            "cpu={} x{}  iterations={} warmup={}\n",
            self.environment.cpu_model,
            self.environment.cpu_count,
            self.options.iterations,
            self.options.warmup,
        ));
        out.push_str(&format!(
            "\n{:<10} {:<38} {:>10} {:>8} {:>10} {:>10} {:>10}\n",
            "lane", "workload", "min ms", "allocs", "alloc KiB", "peak KiB", "digest"
        ));
        for (name, record) in &self.workloads {
            let digest = record
                .output_sha256
                .strip_prefix("sha256:")
                .unwrap_or(&record.output_sha256);
            let short = &digest[..digest.len().min(12)];
            out.push_str(&format!(
                "{:<10} {:<38} {:>10.3} {:>8} {:>10.1} {:>10.1} {:>10}\n",
                record.lane,
                name,
                record.wall_ns_min as f64 / 1_000_000.0,
                record.alloc_count,
                record.alloc_bytes as f64 / 1024.0,
                record.peak_live_bytes as f64 / 1024.0,
                short,
            ));
        }
        out
    }
}
