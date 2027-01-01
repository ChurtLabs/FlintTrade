//! What this computer has for running a model: its processor, memory, disk
//! and graphics card. It is read here and goes nowhere but to the screen.

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use flinttrade_providers::fit::{Card, Computer, Fit, SIZES};
use flinttrade_view::ai_models::{AiComputer, AiSize};
use sysinfo::{CpuRefreshKind, MemoryRefreshKind, System};

/// How long the graphics card's own program may take.
const CARD_LIMIT: Duration = Duration::from_secs(5);

/// Reads the computer whose workspace is at `root`.
pub async fn read(root: &Path) -> Computer {
    let root = root.to_path_buf();
    let basics = tokio::task::spawn_blocking(move || basics(&root)).await;
    let mut computer = basics.unwrap_or_default();
    computer.card = match nvidia().await {
        Some(card) => Some(card),
        None => amd(Path::new("/sys/class/drm")),
    };
    computer
}

fn basics(root: &Path) -> Computer {
    let mut computer = Computer {
        disk_free: fs4::available_space(root).ok(),
        shared: cfg!(all(target_os = "macos", target_arch = "aarch64")),
        ..Computer::default()
    };
    if let Ok(mut system) = System::new() {
        system.refresh_memory_specifics(MemoryRefreshKind::nothing().with_ram());
        system.refresh_cpu_list(CpuRefreshKind::nothing());
        computer.memory = Some(system.total_memory()).filter(|memory| *memory > 0);
        if let Some(first) = system.cpus().first() {
            first.brand().trim().clone_into(&mut computer.processor);
        }
        let cores = System::physical_core_count().unwrap_or(system.cpus().len());
        computer.cores = u32::try_from(cores).ok().filter(|cores| *cores > 0);
    }
    computer
}

/// What NVIDIA's own program says, where there is one.
async fn nvidia() -> Option<Card> {
    let asked = tokio::process::Command::new("nvidia-smi")
        .args([
            "--query-gpu=name,memory.total",
            "--format=csv,noheader,nounits",
        ])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .output();
    let answer = tokio::time::timeout(CARD_LIMIT, asked).await.ok()?.ok()?;
    largest(&String::from_utf8_lossy(&answer.stdout))
}

/// The card with the most memory in `name, MiB` lines.
fn largest(lines: &str) -> Option<Card> {
    let cards = lines.lines().filter_map(|line| {
        let (name, memory) = line.rsplit_once(',')?;
        let memory: u64 = memory.trim().parse().ok()?;
        Some(Card {
            name: name.trim().to_owned(),
            memory: memory.checked_mul(1 << 20)?,
        })
    });
    cards.max_by_key(|card| card.memory)
}

/// What Linux says of an AMD card.
fn amd(folder: &Path) -> Option<Card> {
    let cards = std::fs::read_dir(folder)
        .ok()?
        .flatten()
        .filter_map(|card| {
            let memory = card.path().join("device/mem_info_vram_total");
            let memory = std::fs::read_to_string(memory).ok()?.trim().parse().ok()?;
            Some(Card {
                name: "AMD".to_owned(),
                memory,
            })
        });
    // A part of the processor has some memory set aside, and no more.
    let own = cards.filter(|card| card.memory >= 2 << 30);
    own.max_by_key(|card| card.memory)
}

pub const fn code(fit: Fit) -> &'static str {
    match fit {
        Fit::Well => "well",
        Fit::Slowly => "slowly",
        Fit::Not => "not",
    }
}

/// `computer` for the screen.
pub fn shown(computer: &Computer) -> AiComputer {
    let size = |(size, needs): (&str, u64)| AiSize {
        size: size.to_owned(),
        needs,
        fit: computer.fit(needs).map(|fit| code(fit).to_owned()),
    };
    AiComputer {
        processor: computer.processor.clone(),
        cores: computer.cores,
        memory: computer.memory,
        disk_free: computer.disk_free,
        card: computer.card.as_ref().map(|card| card.name.clone()),
        card_memory: computer.card.as_ref().map(|card| card.memory),
        shared: computer.shared,
        sizes: SIZES.into_iter().map(size).collect(),
        weak: computer.is_weak(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_largest_card_counts() {
        let card = largest("Small, Model 1, 8188\nLarge, 24564\nbroken\n").expect("card");
        assert_eq!((card.name.as_str(), card.memory), ("Large", 24_564 << 20));
        assert_eq!(largest("No devices were found"), None);
    }

    #[test]
    fn a_processors_own_graphics_is_no_card() {
        let dir = tempfile::tempdir().expect("dir");
        let card = |name: &str, memory: u64| {
            let device = dir.path().join(name).join("device");
            std::fs::create_dir_all(&device).expect("folder");
            let file = device.join("mem_info_vram_total");
            std::fs::write(file, format!("{memory}\n")).expect("write");
        };
        card("card0", 512 << 20);
        assert_eq!(amd(dir.path()), None);
        card("card1", 16 << 30);
        assert_eq!(amd(dir.path()).expect("card").memory, 16 << 30);
    }

    #[tokio::test]
    async fn this_computer_has_memory_and_a_disk() {
        let computer = read(Path::new(".")).await;
        assert!(computer.memory.is_some() && computer.disk_free.is_some());
        assert_eq!(shown(&computer).sizes.len(), SIZES.len());
    }
}
