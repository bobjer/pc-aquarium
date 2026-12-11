//! Remote process sampling via SSH from a Linux server.
//!
//! Used for the macOS widget mode. Connects to the server, runs `ps` and `ss`,
//! and builds the same `Snapshot` the rest of the app expects.

use super::{Category, ProcEntry, Snapshot};
use std::collections::HashMap;
use std::io::Read;
use std::net::TcpStream;
use ssh2::Session;

#[derive(Clone, Debug)]
pub struct RemoteConfig {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub key_path: Option<String>,
    pub password: Option<String>,
}

impl Default for RemoteConfig {
    fn default() -> Self {
        Self {
            host: "localhost".into(),
            port: 22,
            user: std::env::var("USER").unwrap_or_else(|_| "root".into()),
            key_path: None,
            password: None,
        }
    }
}

pub struct RemoteSampler {
    config: RemoteConfig,
    session: Option<Session>,
}

impl RemoteSampler {
    pub fn new(config: RemoteConfig) -> Self {
        Self { config, session: None }
    }

    fn connect(&mut self) -> Result<(), String> {
        if self.session.is_some() {
            return Ok(());
        }
        let addr = format!("{}:{}", self.config.host, self.config.port);
        let tcp = TcpStream::connect(&addr).map_err(|e| format!("TCP connect: {e}"))?;
        let mut sess = Session::new().map_err(|e| format!("SSH session: {e}"))?;
        sess.set_tcp_stream(tcp);
        sess.handshake().map_err(|e| format!("handshake: {e}"))?;

        if let Some(key) = &self.config.key_path {
            sess.userauth_pubkey_file(&self.config.user, None, std::path::Path::new(key), None)
                .map_err(|e| format!("pubkey auth: {e}"))?;
        } else if let Some(pass) = &self.config.password {
            sess.userauth_password(&self.config.user, pass)
                .map_err(|e| format!("password auth: {e}"))?;
        } else {
            // Try agent or default keys
            if sess.userauth_agent(&self.config.user).is_err() {
                return Err("no auth method succeeded (try key or password)".into());
            }
        }

        if !sess.authenticated() {
            return Err("authentication failed".into());
        }
        self.session = Some(sess);
        Ok(())
    }

    fn exec(&mut self, cmd: &str) -> Result<String, String> {
        self.connect()?;
        let sess = self.session.as_mut().unwrap();
        let mut channel = sess.channel_session().map_err(|e| format!("channel: {e}"))?;
        channel.exec(cmd).map_err(|e| format!("exec: {e}"))?;
        let mut out = String::new();
        channel.read_to_string(&mut out).map_err(|e| format!("read: {e}"))?;
        channel.wait_close().ok();
        Ok(out)
    }

    pub fn sample(&mut self) -> Result<Snapshot, String> {
        // Processes: pid, user, %cpu, %mem, rss(KB), command
        let ps_out = self.exec("ps -eo pid,user,%cpu,%mem,rss,comm --no-headers 2>/dev/null || ps -eo pid,user,pcpu,pmem,rss,comm --no-headers")?;
        // Network connections with process
        let ss_out = self.exec("ss -tunp 2>/dev/null | tail -n +2 || netstat -tunp 2>/dev/null | tail -n +3")?;
        // Memory summary
        let free_out = self.exec("free -b | awk 'NR==2{print $2,$3}'")?;

        let mut groups: HashMap<String, (String, f32, f32, u32, u32)> = HashMap::new(); // name, mem_mb, cpu, procs, top_pid
        let mut proc_count = 0u32;

        for line in ps_out.lines() {
            let parts: Vec<&str> = line.split_whitespace().collect();
            if parts.len() < 6 { continue; }
            let pid: u32 = parts[0].parse().unwrap_or(0);
            if pid == 0 { continue; }
            let cpu: f32 = parts[2].parse().unwrap_or(0.0);
            let mem_kb: f32 = parts[4].parse().unwrap_or(0.0);
            let name = parts[5].to_string();
            let key = name.to_lowercase();
            proc_count += 1;

            let entry = groups.entry(key).or_insert_with(|| (name.clone(), 0.0, 0.0, 0, pid));
            entry.1 += mem_kb / 1024.0; // MB
            entry.2 += cpu;
            entry.3 += 1;
            if pid > entry.4 { entry.4 = pid; } // rough top pid
        }

        // Parse connections roughly: look for pid= in ss output
        let mut conn_by_pid: HashMap<u32, u32> = HashMap::new();
        for line in ss_out.lines() {
            if let Some(pid_str) = line.split("pid=").nth(1).and_then(|s| s.split(',').next()) {
                if let Ok(pid) = pid_str.parse::<u32>() {
                    *conn_by_pid.entry(pid).or_default() += 1;
                }
            }
        }

        let mut entries = Vec::new();
        for (_key, (name, mem_mb, cpu, procs, pid)) in groups {
            let conns = conn_by_pid.get(&pid).copied().unwrap_or(0);
            entries.push(ProcEntry {
                key: name.clone(),
                name,
                detail: String::new(),
                category: Category::Other, // TODO: reuse categorize()
                school: mem_mb < 50.0 && procs == 1,
                mem_mb,
                cpu,
                procs,
                pid,
                conns,
                countries: Vec::new(), // TODO: geo lookup
                fresh: Vec::new(),
            });
        }

        // Sort by memory descending, limit solo fish
        entries.sort_by(|a, b| b.mem_mb.partial_cmp(&a.mem_mb).unwrap_or(std::cmp::Ordering::Equal));
        if entries.len() > 60 {
            entries.truncate(60);
        }

        let (mem_total_gb, mem_used_gb) = if let Some(line) = free_out.lines().next() {
            let p: Vec<f32> = line.split_whitespace().filter_map(|s| s.parse().ok()).collect();
            if p.len() >= 2 {
                (p[0] / 1e9, p[1] / 1e9)
            } else {
                (0.0, 0.0)
            }
        } else {
            (0.0, 0.0)
        };

        let cpu_total = entries.iter().map(|e| e.cpu).sum::<f32>().min(100.0);

        Ok(Snapshot {
            entries,
            cpu_total,
            mem_used_gb,
            mem_total_gb,
            proc_count,
            conn_count: conn_by_pid.values().sum(),
        })
    }
}
