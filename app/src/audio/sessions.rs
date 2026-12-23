//! Descobre quais programas têm áudio e quais processos pertencem a eles.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use anyhow::Result;
use windows::{
    Win32::{
        Foundation::{CloseHandle, ERROR_NO_MORE_FILES},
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
        },
    },
    core::Interface,
};

use crate::com::ComGuard;

/// O processo que toca o som dos apps feitos com WebView2. O nome é o mesmo para todos eles
/// e não diz de quem é o som: vale o app que o abriu.
pub const WEBVIEW_HOST: &str = "msedgewebview2.exe";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Process {
    pub pid: u32,
    pub parent: u32,
    /// Nome do executável em minúsculas.
    pub exe: String,
}

/// Um programa que o usuário pode marcar na lista de áudio.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AudioApp {
    pub exe: String,
    /// Está tocando som agora.
    pub playing: bool,
}

/// O que os processos abertos dizem dos programas, tenham eles som próprio ou não: marcar um
/// app captura a árvore dele mesmo que ele nunca tenha tocado nada.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AppTree {
    /// De quem abriu para os outros apps com áudio dentro da árvore dele: marcar o primeiro
    /// transmite também o som deles.
    pub carries: BTreeMap<String, BTreeSet<String>>,
    /// Os programas com algum processo aberto.
    pub open: BTreeSet<String>,
}

impl AudioApp {
    pub fn display_name(exe: &str) -> String {
        let stem = exe.strip_suffix(".exe").unwrap_or(exe);
        // O WhatsApp da loja se chama `whatsapp.root.exe`.
        let stem = stem.strip_suffix(".root").filter(|name| !name.is_empty()).unwrap_or(stem);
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
        list
    }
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
        });
        match step(false, &mut entry) {
            Ok(()) => {}
            Err(error) if error.code() == ERROR_NO_MORE_FILES.to_hresult() => return Ok(list),
            // Pela metade, um app aberto pareceria fechado.
            Err(error) => return Err(error.into()),
        }
    }
}

/// O processo do app a que `process` pertence. Para o WebView2 é o primeiro acima dele com
/// outro nome; sem ele (já fechou, ou um ciclo de PIDs reaproveitados), e para os demais
/// programas, é o próprio `process`.
fn owner<'a>(by_pid: &HashMap<u32, &'a Process>, process: &'a Process) -> &'a Process {
    let mut current = process;
    let mut seen = HashSet::from([current.pid]);
    while current.exe == WEBVIEW_HOST {
        match by_pid.get(&current.parent) {
            // O PID 0 é o processo ocioso do Windows, não um app.
            Some(parent) if parent.pid != 0 && seen.insert(parent.pid) => current = parent,
            _ => return process,
        }
    }
    current
}

/// Processos "raiz" de um programa: capturar a árvore deles pega também os filhos,
/// que é onde navegadores e o Discord costumam tocar o som. O nome do WebView2 só vale para
/// os que não têm dono: os outros respondem pelo app que os abriu.
pub fn root_pids(processes: &[Process], exe: &str) -> Vec<u32> {
    let by_pid: HashMap<u32, &Process> = processes.iter().map(|p| (p.pid, p)).collect();
    let mut roots = Vec::new();
    for process in
        processes.iter().filter(|p| p.exe == exe && p.pid != 0 && owner(&by_pid, p).exe == exe)
    {
        let mut current = process;
        let mut seen = HashSet::from([current.pid]);
        while let Some(parent) = by_pid.get(&current.parent) {
            // PIDs são reaproveitados, então a cadeia pode formar um ciclo.
            if parent.exe != exe || !seen.insert(parent.pid) {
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

/// Se `child` descende de `ancestor` pela cadeia de pais. Um ciclo (PIDs reaproveitados)
/// termina a busca.
fn descends_from(by_pid: &HashMap<u32, &Process>, child: u32, ancestor: u32) -> bool {
    let mut seen = HashSet::from([child]);
    let mut current = by_pid.get(&child);
    while let Some(parent) = current.and_then(|process| by_pid.get(&process.parent)) {
        if !seen.insert(parent.pid) {
            break;
        }
        if parent.pid == ancestor {
            return true;
        }
        current = Some(parent);
    }
    false
}

/// Tira das raízes as que já estão dentro da árvore de outra raiz, para o mesmo som não
/// ser capturado duas vezes (o que dobraria o volume). Duas raízes que parecem descender
/// uma da outra (ciclo) ficam as duas. A lista sai ordenada e sem repetidos.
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
    let descends = |child: u32, from: u32| {
        let mut seen = HashSet::from([child]);
        let mut current = by_pid.get(&child);
        while let Some(parent) = current.and_then(|process| by_pid.get(&process.parent)) {
            // PIDs reaproveitados podem formar um ciclo.
            if !seen.insert(parent.pid) {
                break;
            }
            if parent.pid == from {
                return true;
            }
            current = Some(parent);
        }
        false
    };
    // Num ciclo, cada uma parece descender da outra: nenhuma serve.
    roots.iter().copied().find(|&top| {
        roots.iter().all(|&root| root == top || (descends(root, top) && !descends(top, root)))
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

/// Programas com áudio, ordenados por nome, e o que cada programa aberto leva junto. O
/// próprio Keep fica de fora.
pub fn audio_apps() -> Result<(Vec<AudioApp>, AppTree)> {
    Ok(apps_from(&session_pids()?, &processes()?, std::process::id()))
}

/// Agrupa as sessões de áudio (PID e se está tocando) pelo programa a que pertencem, e diz
/// o que cada programa aberto leva junto. `own` é o PID do Keep.
pub fn apps_from(
    sessions: &[(u32, bool)],
    processes: &[Process],
    own: u32,
) -> (Vec<AudioApp>, AppTree) {
    let by_pid: HashMap<u32, &Process> = processes.iter().map(|p| (p.pid, p)).collect();
    let owned: Vec<(u32, bool, &str)> = sessions
        .iter()
        .filter_map(|&(pid, playing)| {
            let app = owner(&by_pid, by_pid.get(&pid)?);
            (app.pid != own).then_some((pid, playing, app.exe.as_str()))
        })
        .collect();
    let mut apps = BTreeMap::<&str, bool>::new();
    for &(_, playing, exe) in &owned {
        *apps.entry(exe).or_default() |= playing;
    }
    let apps =
        apps.into_iter().map(|(exe, playing)| AudioApp { exe: exe.to_owned(), playing }).collect();
    let mut tree = AppTree::default();
    for process in processes.iter().filter(|p| p.pid != 0) {
        // Um WebView2 com dono não responde pelo nome comum (veja `root_pids`).
        if owner(&by_pid, process).exe == process.exe {
            tree.open.insert(process.exe.clone());
        }
    }
    // De cada som para cima: a captura de qualquer programa no caminho o inclui.
    for &(pid, _, exe) in &owned {
        let mut seen = HashSet::from([pid]);
        let mut current = by_pid.get(&pid).copied();
        while let Some(parent) = current.and_then(|process| by_pid.get(&process.parent).copied()) {
            // PIDs são reaproveitados, então a cadeia pode formar um ciclo.
            if parent.pid == 0 || !seen.insert(parent.pid) {
                break;
            }
            if parent.exe != exe && owner(&by_pid, parent).exe == parent.exe {
                tree.carries.entry(parent.exe.clone()).or_default().insert(exe.to_owned());
            }
            current = Some(parent);
        }
    }
    (apps, tree)
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    fn p(pid: u32, parent: u32, exe: &str) -> Process {
        Process { pid, parent, exe: exe.into() }
    }

    #[test]
    fn a_program_started_by_another_marked_program_is_not_captured_twice() {
        let list = [
            p(1, 0, "explorer.exe"),
            p(10, 1, "launcher.exe"),
            p(20, 10, "jogo.exe"),
            p(21, 20, "jogo.exe"),
            p(30, 1, "musica.exe"),
        ];
        // O jogo é filho do launcher: a árvore do launcher já inclui o som dele.
        assert_eq!(prune_descendants(&list, vec![10, 20, 30]), vec![10, 30]);
        assert_eq!(prune_descendants(&list, vec![20, 10]), vec![10]);
        assert_eq!(prune_descendants(&list, vec![30, 30, 20]), vec![20, 30], "sem repetidos");
        assert!(prune_descendants(&list, Vec::new()).is_empty());
    }

    #[test]
    fn pruning_survives_cycles_from_reused_pids() {
        // Numa listagem com ciclo, nenhuma raiz pode eliminar a outra: ficam as duas.
        let list = [p(10, 20, "a.exe"), p(20, 10, "b.exe")];
        assert_eq!(prune_descendants(&list, vec![10, 20]), vec![10, 20]);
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

    /// WhatsApp e Epic abertos, cada um com o próprio WebView2.
    pub fn webview_apps() -> Vec<Process> {
        vec![
            p(10, 1, "whatsapp.root.exe"),
            p(11, 10, WEBVIEW_HOST),
            p(12, 11, WEBVIEW_HOST),
            p(20, 1, "epicgameslauncher.exe"),
            p(21, 20, WEBVIEW_HOST),
        ]
    }

    #[test]
    fn webview_sound_belongs_to_the_app_that_opened_it() {
        let list = webview_apps();
        let app = |exe: &str, playing| AudioApp { exe: exe.into(), playing };
        assert_eq!(
            apps_from(&[(12, true), (21, false)], &list, 99).0,
            [app("epicgameslauncher.exe", false), app("whatsapp.root.exe", true)]
        );
        // O som do próprio app e o do WebView2 dele são uma linha só.
        assert_eq!(
            apps_from(&[(10, false), (12, true)], &list, 99).0,
            [app("whatsapp.root.exe", true)]
        );
        // O Keep não aparece, nem por um WebView2 aberto por ele.
        assert!(apps_from(&[(10, true), (12, true)], &list, 10).0.is_empty());
    }

    #[test]
    fn the_webview_name_does_not_reach_the_apps_that_use_it() {
        let list = webview_apps();
        assert_eq!(root_pids(&list, "whatsapp.root.exe"), vec![10]);
        assert_eq!(root_pids(&list, "epicgameslauncher.exe"), vec![20]);
        assert!(root_pids(&list, WEBVIEW_HOST).is_empty());
    }

    #[test]
    fn a_webview_without_a_living_owner_keeps_its_own_name() {
        // O app que o abriu fechou: não dá para saber de quem é o som.
        let mut list = webview_apps();
        list.push(p(30, 77, WEBVIEW_HOST));
        list.push(p(31, 30, WEBVIEW_HOST));
        let orphan = || AudioApp { exe: WEBVIEW_HOST.into(), playing: true };
        assert_eq!(apps_from(&[(31, true)], &list, 99).0, [orphan()]);
        assert_eq!(root_pids(&list, WEBVIEW_HOST), vec![30], "sem os que têm dono");
        // O PID 0 é o processo ocioso do Windows, não um app.
        let idle = [p(0, 0, "[system process]"), p(5, 0, WEBVIEW_HOST)];
        assert_eq!(apps_from(&[(5, true)], &idle, 99).0, [orphan()]);
        // PIDs reaproveitados podem formar um ciclo.
        let cycle = [p(5, 6, WEBVIEW_HOST), p(6, 5, WEBVIEW_HOST)];
        assert_eq!(apps_from(&[(5, true)], &cycle, 99).0, [orphan()]);
        assert!(!root_pids(&cycle, WEBVIEW_HOST).is_empty());
    }

    /// O que cada programa aberto leva junto.
    fn carried(sessions: &[u32], list: &[Process], own: u32) -> Vec<(String, Vec<String>)> {
        let sessions: Vec<_> = sessions.iter().map(|&pid| (pid, false)).collect();
        let (_, tree) = apps_from(&sessions, list, own);
        tree.carries.into_iter().map(|(exe, others)| (exe, Vec::from_iter(others))).collect()
    }

    fn row(exe: &str, carries: &[&str]) -> (String, Vec<String>) {
        (exe.to_owned(), carries.iter().map(|&exe| exe.to_owned()).collect())
    }

    #[test]
    fn an_app_carries_the_ones_it_opened() {
        let list = [p(10, 1, "chrome.exe"), p(11, 10, "discord.exe"), p(12, 11, "discord.exe")];
        let expected = [row("chrome.exe", &["discord.exe"])];
        assert_eq!(carried(&[10, 11], &list, 99), expected);
        // Navegadores e o Discord tocam o som num processo filho.
        assert_eq!(carried(&[10, 12], &list, 99), expected);
        // O motor captura o Chrome marcado mesmo que ele ainda não tenha tocado nada.
        assert_eq!(carried(&[12], &list, 99), expected);
        // Sem som, o Discord não é avisado; e o Keep nunca é.
        assert!(carried(&[10], &list, 99).is_empty());
        let keep = [p(10, 1, "chrome.exe"), p(11, 10, "keep.exe")];
        assert!(carried(&[10, 11], &keep, 11).is_empty());
    }

    #[test]
    fn everyone_on_the_way_up_carries_the_sound() {
        let mut list = webview_apps();
        list.push(p(1, 0, "explorer.exe"));
        list.push(p(30, 1, "steam.exe"));
        list.push(p(31, 30, "jogo.exe"));
        // Nem o Explorer nem a Steam têm som próprio, e o WebView2 responde pelo dono.
        assert_eq!(
            carried(&[12, 21, 31], &list, 99),
            [
                row("explorer.exe", &["epicgameslauncher.exe", "jogo.exe", "whatsapp.root.exe"]),
                row("steam.exe", &["jogo.exe"]),
            ]
        );
    }

    #[test]
    fn what_an_app_carries_is_what_the_engine_captures_with_it() {
        let mut list = webview_apps();
        list.push(p(1, 0, "explorer.exe"));
        // Aberto por um app WebView2: o som passa pelo WebView2, que não vale como app.
        list.push(p(13, 12, "chamada.exe"));
        // Um WebView2 sem dono pode ser marcado e leva o que abriu.
        list.push(p(40, 77, WEBVIEW_HOST));
        list.push(p(41, 40, "outro.exe"));
        let sounds = [12, 13, 21, 41];
        let sessions: Vec<_> = sounds.iter().map(|&pid| (pid, true)).collect();
        let (apps, tree) = apps_from(&sessions, &list, 99);
        let by_pid: HashMap<u32, &Process> = list.iter().map(|p| (p.pid, p)).collect();
        let names: BTreeSet<_> = list.iter().map(|process| process.exe.clone()).collect();
        for exe in &names {
            let roots = root_pids(&list, exe);
            let expected: BTreeSet<_> = sounds
                .iter()
                .filter(|&&pid| roots.iter().any(|&root| descends_from(&by_pid, pid, root)))
                .map(|pid| owner(&by_pid, by_pid[pid]).exe.clone())
                .filter(|other| other != exe)
                .collect();
            assert_eq!(tree.carries.get(exe).cloned().unwrap_or_default(), expected, "{exe}");
            assert_eq!(tree.open.contains(exe), !roots.is_empty(), "{exe}");
        }
        assert_eq!(apps.len(), 4, "{apps:?}");
    }

    #[test]
    fn carrying_survives_cycles_from_reused_pids() {
        let cycle = [p(5, 6, "a.exe"), p(6, 5, "b.exe")];
        assert_eq!(carried(&[5], &cycle, 99), [row("b.exe", &["a.exe"])]);
    }

    #[test]
    fn a_program_is_open_with_or_without_sound() {
        let mut list = webview_apps();
        list.push(p(0, 0, "[system process]"));
        let open = apps_from(&[], &list, 99).1.open;
        // O WebView2 com dono não é um app aberto: responde pelo dono.
        assert_eq!(Vec::from_iter(open), ["epicgameslauncher.exe", "whatsapp.root.exe"]);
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
        assert_eq!(AudioApp::display_name("whatsapp.root.exe"), "Whatsapp");
        // Só o fim do nome é tirado, e nunca o nome inteiro.
        assert_eq!(AudioApp::display_name("root.exe"), "Root");
        assert_eq!(AudioApp::display_name(".root.exe"), ".root");
        assert_eq!(AudioApp::display_name("app.root.beta.exe"), "App.root.beta");
    }
}
