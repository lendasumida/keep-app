//! Descobre quais programas têm áudio e quais processos pertencem a eles.

use std::collections::{BTreeMap, HashMap, HashSet};

use anyhow::Result;
use windows::{
    Win32::{
        Foundation::{CloseHandle, ERROR_NO_MORE_FILES, FILETIME},
        Media::Audio::{
            AudioSessionStateActive, DEVICE_STATE_ACTIVE, IAudioSessionControl2,
            IAudioSessionManager2, IMMDeviceEnumerator, MMDeviceEnumerator, eRender,
        },
        System::{
            Com::{CLSCTX_ALL, CoCreateInstance},
            Diagnostics::ToolHelp::{
                CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
                TH32CS_SNAPPROCESS,
            },
            Threading::{GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION},
        },
    },
    core::Interface,
};

use crate::com::ComGuard;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Process {
    pub pid: u32,
    pub parent: u32,
    /// Nome do executável em minúsculas.
    pub exe: String,
    /// Horário de criação do processo pelo kernel (100 ns); `0` se indisponível.
    pub created: u64,
}

/// Um programa que o usuário pode marcar na lista de áudio.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioApp {
    pub exe: String,
    /// Está tocando som agora.
    pub playing: bool,
}

impl AudioApp {
    pub fn display_name(exe: &str) -> String {
        let stem = exe.strip_suffix(".exe").unwrap_or(exe);
        let mut chars = stem.chars();
        match chars.next() {
            Some(first) => first.to_uppercase().chain(chars).collect(),
            None => exe.to_owned(),
        }
    }
}

pub fn processes() -> Result<Vec<Process>> {
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0)?;
        let list = walk(|first, entry| {
            if first { Process32FirstW(snapshot, entry) } else { Process32NextW(snapshot, entry) }
        });
        let _ = CloseHandle(snapshot);
        let mut list = list?;
        for process in &mut list {
            process.created = process_creation_time(process.pid);
        }
        Ok(list)
    }
}

/// Horário de criação do processo pelo kernel (em 100 ns); `0` se inacessível.
fn process_creation_time(pid: u32) -> u64 {
    if pid == 0 {
        return 0;
    }
    unsafe {
        let Ok(handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return 0;
        };
        let (mut created, mut exit, mut kernel, mut user) =
            (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
        let ok = GetProcessTimes(handle, &mut created, &mut exit, &mut kernel, &mut user).is_ok();
        let _ = CloseHandle(handle);
        if ok {
            (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime)
        } else {
            0
        }
    }
}

/// Um pai real não pode ter sido criado depois do filho; se o PID do pai foi reciclado,
/// o horário de criação entrega a troca.
fn valid_parent(child: &Process, parent: &Process) -> bool {
    child.created == 0 || parent.created == 0 || parent.created <= child.created
}

/// Percorre a listagem do Windows; `step` recebe `true` no primeiro passo.
fn walk(
    mut step: impl FnMut(bool, &mut PROCESSENTRY32W) -> windows::core::Result<()>,
) -> Result<Vec<Process>> {
    let mut list = Vec::new();
    let mut entry =
        PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
    // Sempre há processos, então até o primeiro passo precisa dar certo.
    step(true, &mut entry)?;
    loop {
        let len = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(entry.szExeFile.len());
        list.push(Process {
            pid: entry.th32ProcessID,
            parent: entry.th32ParentProcessID,
            exe: String::from_utf16_lossy(&entry.szExeFile[..len]).to_lowercase(),
            created: 0,
        });
        match step(false, &mut entry) {
            Ok(()) => {}
            Err(error) if error.code() == ERROR_NO_MORE_FILES.to_hresult() => return Ok(list),
            // Pela metade, um app aberto pareceria fechado.
            Err(error) => return Err(error.into()),
        }
    }
}

fn descends_from(by_pid: &HashMap<u32, &Process>, child: u32, ancestor: u32) -> bool {
    let mut seen = HashSet::from([child]);
    let mut current = by_pid.get(&child).copied();
    while let Some(proc_now) = current {
        let Some(&parent) = by_pid.get(&proc_now.parent) else {
            break;
        };
        if !valid_parent(proc_now, parent) || !seen.insert(parent.pid) {
            break;
        }
        if parent.pid == ancestor {
            return true;
        }
        current = Some(parent);
    }
    false
}

/// Processos "raiz" de um programa: capturar a árvore deles pega também os filhos,
/// que é onde navegadores e o Discord costumam tocar o som.
pub fn root_pids(processes: &[Process], exe: &str) -> Vec<u32> {
    let by_pid: HashMap<u32, &Process> = processes.iter().map(|p| (p.pid, p)).collect();
    let mut roots = Vec::new();
    for process in processes.iter().filter(|p| p.exe == exe && p.pid != 0) {
        let mut current = process;
        let mut seen = HashSet::from([current.pid]);
        while let Some(&parent) = by_pid.get(&current.parent) {
            // PIDs são reaproveitados, então a cadeia pode formar um ciclo ou apontar para um processo mais novo.
            if parent.exe != exe || !valid_parent(current, parent) || !seen.insert(parent.pid) {
                break;
            }
            current = parent;
        }
        if !roots.contains(&current.pid) {
            roots.push(current.pid);
        }
    }
    roots.sort_unstable();
    roots
}

/// Remove PIDs que já descendem de outro PID do conjunto, evitando capturar a mesma árvore
/// duas vezes no modo "só os programas marcados" (o que dobraria o volume e criaria eco).
pub fn prune_descendants(processes: &[Process], mut roots: Vec<u32>) -> Vec<u32> {
    roots.sort_unstable();
    roots.dedup();
    let by_pid: HashMap<u32, &Process> = processes.iter().map(|p| (p.pid, p)).collect();
    let all = roots.clone();
    roots.retain(|&pid| {
        !all.iter().any(|&other| {
            other != pid
                && descends_from(&by_pid, pid, other)
                && !descends_from(&by_pid, other, pid)
        })
    });
    roots
}

/// Das raízes de um programa, aquela cuja árvore contém todas as outras. Um programa pode
/// se abrir de novo por meio de outro, e a árvore de cima já inclui a de baixo. `None` se
/// não há raízes ou se há árvores separadas.
pub fn covering_root(processes: &[Process], roots: &[u32]) -> Option<u32> {
    let by_pid: HashMap<u32, &Process> = processes.iter().map(|p| (p.pid, p)).collect();
    // Num ciclo, cada uma parece descender da outra: nenhuma serve.
    roots.iter().copied().find(|&top| {
        roots.iter().all(|&root| {
            root == top || (descends_from(&by_pid, root, top) && !descends_from(&by_pid, top, root))
        })
    })
}

/// PIDs com sessão de áudio em qualquer saída ativa, e se estão tocando.
fn session_pids() -> Result<Vec<(u32, bool)>> {
    let _com = ComGuard::new()?;
    let mut pids = Vec::new();
    unsafe {
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let devices = enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
        for d in 0..devices.GetCount()? {
            // Um dispositivo com problema não deve esconder os outros.
            let Ok(manager) = devices
                .Item(d)
                .and_then(|dev| dev.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None))
            else {
                continue;
            };
            let Ok(sessions) = manager.GetSessionEnumerator() else { continue };
            for s in 0..sessions.GetCount().unwrap_or(0) {
                let Ok(control) =
                    sessions.GetSession(s).and_then(|c| c.cast::<IAudioSessionControl2>())
                else {
                    continue;
                };
                let pid = control.GetProcessId().unwrap_or(0);
                if pid != 0 {
                    let playing =
                        control.GetState().is_ok_and(|state| state == AudioSessionStateActive);
                    pids.push((pid, playing));
                }
            }
        }
    }
    Ok(pids)
}

/// Programas com áudio, ordenados por nome. O próprio Keep fica de fora.
pub fn audio_apps() -> Result<Vec<AudioApp>> {
    let sessions = session_pids()?;
    let processes = processes()?;
    let own = std::process::id();
    let by_pid: HashMap<u32, &Process> = processes.iter().map(|p| (p.pid, p)).collect();
    let mut apps = BTreeMap::<String, bool>::new();
    for (pid, playing) in sessions {
        if pid == own {
            continue;
        }
        if let Some(process) = by_pid.get(&pid) {
            *apps.entry(process.exe.clone()).or_default() |= playing;
        }
    }
    Ok(apps.into_iter().map(|(exe, playing)| AudioApp { exe, playing }).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(pid: u32, parent: u32, exe: &str) -> Process {
        Process { pid, parent, exe: exe.into(), created: 0 }
    }

    #[test]
    fn climbs_to_the_top_process_of_the_same_program() {
        let list = [
            p(1, 0, "explorer.exe"),
            p(10, 1, "chrome.exe"),
            p(11, 10, "chrome.exe"),
            p(12, 11, "chrome.exe"),
            p(20, 1, "chrome.exe"),
        ];
        assert_eq!(root_pids(&list, "chrome.exe"), vec![10, 20]);
        assert!(root_pids(&list, "discord.exe").is_empty());
    }

    #[test]
    fn prunes_descendant_roots_and_ignores_recycled_newer_parents() {
        let list = [
            Process { pid: 1, parent: 0, exe: "explorer.exe".into(), created: 10 },
            Process { pid: 10, parent: 1, exe: "steam.exe".into(), created: 20 },
            Process { pid: 20, parent: 10, exe: "game.exe".into(), created: 30 },
            Process { pid: 30, parent: 10, exe: "helper.exe".into(), created: 35 },
            Process { pid: 40, parent: 30, exe: "steam.exe".into(), created: 40 },
        ];
        assert_eq!(prune_descendants(&list, vec![10, 20, 40]), vec![10]);

        // PID 50 reciclado depois de 60: não pode ser tratado como pai verdadeiro de 60.
        let reused = [
            Process { pid: 60, parent: 50, exe: "discord.exe".into(), created: 100 },
            Process { pid: 50, parent: 1, exe: "discord.exe".into(), created: 200 },
        ];
        assert_eq!(root_pids(&reused, "discord.exe"), vec![50, 60]);
        assert_eq!(covering_root(&reused, &[50, 60]), None);
    }

    #[test]
    fn survives_pid_reuse_cycles() {
        let list = [p(5, 6, "a.exe"), p(6, 5, "a.exe")];
        assert!(!root_pids(&list, "a.exe").is_empty());
    }

    #[test]
    fn one_tree_covers_a_program_only_when_the_others_are_inside_it() {
        // 30 foi aberto por um auxiliar de 10; 40 foi aberto à parte.
        let mut list = vec![
            p(1, 0, "explorer.exe"),
            p(10, 1, "app.exe"),
            p(20, 10, "helper.exe"),
            p(30, 20, "app.exe"),
        ];
        assert_eq!(root_pids(&list, "app.exe"), vec![10, 30]);
        assert_eq!(covering_root(&list, &[10, 30]), Some(10));
        list.push(p(40, 1, "app.exe"));
        assert_eq!(covering_root(&list, &[10, 30, 40]), None);
        assert_eq!(covering_root(&list, &[40]), Some(40));
        assert_eq!(covering_root(&list, &[]), None);
        // Num ciclo não dá para saber quem contém quem.
        let cycle = [p(5, 6, "a.exe"), p(6, 5, "a.exe")];
        assert_eq!(covering_root(&cycle, &[5, 6]), None);
    }

    #[test]
    fn the_real_listing_ends_cleanly() {
        let list = processes().unwrap();
        assert!(list.iter().any(|process| process.pid == std::process::id()));
    }

    #[test]
    fn a_listing_cut_short_is_an_error() {
        use windows::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_NO_MORE_FILES};
        let end = || Err(windows::core::Error::from(ERROR_NO_MORE_FILES.to_hresult()));
        let denied = || Err(windows::core::Error::from(ERROR_ACCESS_DENIED.to_hresult()));
        let run = |steps: Vec<windows::core::Result<()>>| {
            let mut steps = steps.into_iter();
            walk(move |_, _| steps.next().expect("passo além do fim"))
        };
        assert_eq!(run(vec![Ok(()), Ok(()), end()]).unwrap().len(), 2);
        // Uma lista pela metade faria um app aberto parecer fechado.
        assert!(run(vec![Ok(()), denied()]).is_err());
        assert!(run(vec![denied()]).is_err());
        // Sempre há processos: uma listagem vazia também é falha.
        assert!(run(vec![end()]).is_err());
    }

    #[test]
    fn names_are_readable() {
        assert_eq!(AudioApp::display_name("discord.exe"), "Discord");
    }
}
