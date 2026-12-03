//! Um Keep por sessão do Windows: quem abre o segundo pede ao primeiro que mostre a
//! janela.

use std::{
    sync::Arc,
    thread::JoinHandle,
    time::{Duration, Instant},
};

use anyhow::Result;
use windows::{
    Win32::{
        Foundation::{
            CloseHandle, ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, ERROR_FILE_NOT_FOUND,
            GetLastError, HANDLE, WAIT_ABANDONED, WAIT_FAILED, WAIT_OBJECT_0,
        },
        System::Threading::{
            CreateEventW, CreateMutexW, INFINITE, OpenMutexW, ReleaseMutex, ResetEvent,
            SYNCHRONIZATION_SYNCHRONIZE, SetEvent, WaitForMultipleObjects, WaitForSingleObject,
        },
        UI::WindowsAndMessaging::{
            ASFW_ANY, AllowSetForegroundWindow, MB_ICONINFORMATION, MB_OK, MB_SETFOREGROUND,
            MessageBoxW,
        },
    },
    core::{HSTRING, PCWSTR},
};

pub const NAME: &str = r"Local\Keep.Instancia";
/// Quanto esperar a janela aberta responder.
pub const ANSWER_LIMIT: Duration = Duration::from_secs(5);
pub const OTHER_VERSION: &str = "Outra versão do Keep já está aberta. Saia dela pelo ícone na \
     bandeja (Sair) e abra novamente.";
pub const NOT_RESPONDING: &str = "O Keep já está aberto, mas não respondeu. Encerre-o pelo \
     Gerenciador de Tarefas e abra novamente.";

/// O que fazer depois de uma abertura.
pub enum Launch {
    /// Seguir abrindo, com a posse dos objetos de sincronização.
    Proceed(Instance),
    /// A janela já aberta se mostrou: é só sair.
    Shown,
    /// Avisar a pessoa e sair.
    Blocked(&'static str),
    /// O Windows recusou a inicialização da proteção.
    Unavailable(windows::core::HRESULT),
}

/// A presença deste Keep. Largar o valor libera o lugar.
pub struct Instance {
    /// Existe enquanto houver um Keep aberto, de qualquer versão.
    _open: Handle,
    /// Existe enquanto houver um Keep desta versão.
    _version: Handle,
    show: Arc<Handle>,
    answered: Handle,
    stop: Arc<Handle>,
    listener: Option<JoinHandle<()>>,
}

impl Instance {
    /// Chama `on_show`, em outra thread, a cada vez que alguém abrir o Keep de novo.
    pub fn listen(&mut self, on_show: impl Fn() + Send + 'static) -> Result<()> {
        let (stop, show) = (self.stop.clone(), self.show.clone());
        let listener = std::thread::Builder::new().name("instance".into()).spawn(move || {
            let events = [stop.0, show.0];
            // Só o segundo evento é um pedido; o primeiro, ou um erro, encerra.
            while unsafe { WaitForMultipleObjects(&events, false, INFINITE) }.0
                == WAIT_OBJECT_0.0 + 1
            {
                on_show();
            }
        })?;
        self.listener = Some(listener);
        Ok(())
    }

    /// Diz a quem pediu que a janela foi mostrada.
    pub fn answer(&self) {
        if let Err(error) = unsafe { SetEvent(self.answered.0) } {
            log::warn!("a segunda abertura não foi avisada: {error}");
        }
    }
}

impl Drop for Instance {
    fn drop(&mut self) {
        if let Some(listener) = self.listener.take()
            && unsafe { SetEvent(self.stop.0) }.is_ok()
        {
            let _ = listener.join();
        }
    }
}

/// Um objeto de sincronização do Windows, fechado ao ser largado.
struct Handle(HANDLE);

// SAFETY: os objetos de sincronização podem ser usados por qualquer thread.
unsafe impl Send for Handle {}
unsafe impl Sync for Handle {}

impl Drop for Handle {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// A posse inicial do mutex precisa ser solta antes de uma segunda abertura esperar.
struct ClaimGuard<'a>(&'a Handle);

impl Drop for ClaimGuard<'_> {
    fn drop(&mut self) {
        let _ = unsafe { ReleaseMutex((self.0).0) };
    }
}

/// `replacing`: a versão aberta pelo atualizador, que segue mesmo com a anterior aberta.
pub fn launch(name: &str, version: &str, replacing: bool, limit: Duration) -> Launch {
    let deadline = Instant::now() + limit;
    let launch = || {
        let result = claim(name, version, replacing, deadline)?;
        match result {
            // A instância anterior pode estar saindo. Os objetos do pedido foram fechados
            // por claim; confira de novo sem manter viva a presença anterior.
            Launch::Blocked(message) if message == OTHER_VERSION || message == NOT_RESPONDING => {
                if message == OTHER_VERSION {
                    std::thread::sleep(Duration::from_millis(200).min(limit));
                }
                claim(name, version, replacing, deadline)
            }
            _ => Ok(result),
        }
    };
    launch().unwrap_or_else(|error: windows::core::Error| {
        // Um Keep aberto como administrador não deixa os outros usarem os objetos dele.
        if error.code() == ERROR_ACCESS_DENIED.to_hresult() {
            Launch::Blocked(NOT_RESPONDING)
        } else {
            Launch::Unavailable(error.code())
        }
    })
}

fn claim(
    name: &str,
    version: &str,
    replacing: bool,
    deadline: Instant,
) -> windows::core::Result<Launch> {
    let remaining = || {
        u32::try_from(deadline.saturating_duration_since(Instant::now()).as_millis())
            .unwrap_or(u32::MAX - 1)
    };
    let object = |suffix: &str| HSTRING::from(format!("{name}.{suffix}"));
    let version_name = object(&format!("versao.{version}"));

    // Quem cria fica com o mutex até se apresentar por inteiro, para quem chegar no meio
    // não concluir que é outra versão.
    let open_name = object("aberto");
    let open = Handle(unsafe { CreateMutexW(None, true, &open_name)? });
    let existed = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
    if existed {
        match unsafe { WaitForSingleObject(open.0, remaining()) } {
            WAIT_OBJECT_0 | WAIT_ABANDONED => {}
            WAIT_FAILED => return Err(windows::core::Error::from_thread()),
            _ => return Ok(Launch::Blocked(NOT_RESPONDING)),
        }
    }
    let guard = ClaimGuard(&open);
    let same_version = if existed {
        match unsafe { OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, &version_name) } {
            Ok(handle) => {
                drop(Handle(handle));
                true
            }
            Err(error) if error.code() == ERROR_FILE_NOT_FOUND.to_hresult() => false,
            Err(error) => return Err(error),
        }
    } else {
        false
    };
    if existed && !same_version && !replacing {
        return Ok(Launch::Blocked(OTHER_VERSION));
    }
    // Durante a atualização, as duas versões podem ouvir ao mesmo tempo.
    let show = Handle(unsafe {
        CreateEventW(None, false, false, &object(&format!("mostrar.{version}")))?
    });
    let answered = Handle(unsafe {
        CreateEventW(None, true, false, &object(&format!("respondido.{version}")))?
    });

    if same_version {
        drop(guard);
        drop(open);
        if remaining() == 0 {
            return Ok(Launch::Blocked(NOT_RESPONDING));
        }
        unsafe {
            // Uma resposta antiga não vale para este pedido.
            ResetEvent(answered.0)?;
            // Esta abertura veio da pessoa: passa adiante a vez de ir para a frente.
            let _ = AllowSetForegroundWindow(ASFW_ANY);
            SetEvent(show.0)?;
        }
        return match unsafe { WaitForSingleObject(answered.0, remaining()) } {
            WAIT_OBJECT_0 => Ok(Launch::Shown),
            WAIT_FAILED => Err(windows::core::Error::from_thread()),
            _ => Ok(Launch::Blocked(NOT_RESPONDING)),
        };
    }

    let version = Handle(unsafe { CreateMutexW(None, false, &version_name)? });
    let stop = Handle(unsafe { CreateEventW(None, true, false, PCWSTR::null())? });
    drop(guard);
    Ok(Launch::Proceed(Instance {
        _open: open,
        _version: version,
        show: Arc::new(show),
        answered,
        stop: Arc::new(stop),
        listener: None,
    }))
}

/// Um aviso do Windows, para quando o Keep não vai abrir.
pub fn show_message(text: &str) {
    unsafe {
        MessageBoxW(
            None,
            &HSTRING::from(text),
            &HSTRING::from("Keep"),
            MB_OK | MB_ICONINFORMATION | MB_SETFOREGROUND,
        );
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Barrier, mpsc};

    use super::*;

    const LONG: Duration = Duration::from_secs(10);
    const SHORT: Duration = Duration::from_millis(200);

    /// Nomes próprios de cada teste: o Keep de verdade pode estar aberto.
    fn name(label: &str) -> String {
        format!(r"Local\keep-teste-{label}-{}", std::process::id())
    }

    fn first(name: &str) -> Instance {
        match launch(name, "1.0.0", false, SHORT) {
            Launch::Proceed(instance) => instance,
            _ => panic!("era o primeiro"),
        }
    }

    /// Passa a ouvir; cada pedido chega pelo canal.
    fn requests(instance: &mut Instance) -> mpsc::Receiver<()> {
        let (sender, receiver) = mpsc::channel();
        instance
            .listen(move || {
                let _ = sender.send(());
            })
            .unwrap();
        receiver
    }

    fn open_in_background(name: &str) -> std::thread::JoinHandle<Launch> {
        let name = name.to_owned();
        std::thread::spawn(move || launch(&name, "1.0.0", false, LONG))
    }

    #[test]
    fn the_second_opening_asks_the_first_to_show_itself() {
        let name = name("pede");
        let mut running = first(&name);
        let asked = requests(&mut running);
        let second = open_in_background(&name);
        asked.recv_timeout(LONG).expect("o pedido não chegou");
        assert!(!second.is_finished(), "saiu antes da resposta");
        running.answer();
        assert!(matches!(second.join().unwrap(), Launch::Shown));
    }

    #[test]
    fn two_quick_openings_are_both_answered() {
        enum Activity {
            Opened(Launch),
            Requested,
        }

        let name = name("duas");
        let barrier = Arc::new(Barrier::new(3));
        let (sender, receiver) = mpsc::channel();
        let openings = (0..3)
            .map(|_| {
                let (name, barrier, sender) = (name.clone(), barrier.clone(), sender.clone());
                std::thread::spawn(move || {
                    barrier.wait();
                    let _ = sender.send(Activity::Opened(launch(&name, "1.0.0", false, LONG)));
                })
            })
            .collect::<Vec<_>>();
        let Activity::Opened(Launch::Proceed(mut running)) = receiver.recv_timeout(LONG).unwrap()
        else {
            panic!("uma abertura precisa possuir a instância");
        };
        running
            .listen(move || {
                let _ = sender.send(Activity::Requested);
            })
            .unwrap();
        let mut shown = 0;
        while shown < 2 {
            match receiver.recv_timeout(LONG).unwrap() {
                Activity::Requested => running.answer(),
                Activity::Opened(Launch::Shown) => shown += 1,
                Activity::Opened(_) => panic!("a abertura não encontrou a janela existente"),
            }
        }
        for worker in openings {
            worker.join().unwrap();
        }
    }

    #[test]
    fn a_request_made_before_listening_is_kept() {
        let name = name("cedo");
        let mut running = first(&name);
        let second = open_in_background(&name);
        let show = running.show.0;
        assert_eq!(unsafe { WaitForSingleObject(show, LONG.as_millis() as u32) }, WAIT_OBJECT_0);
        // A espera consumiu o pedido; devolva-o para o listener que ainda vai abrir.
        unsafe { SetEvent(show) }.unwrap();
        let asked = requests(&mut running);
        asked.recv_timeout(LONG).expect("o pedido se perdeu");
        running.answer();
        assert!(matches!(second.join().unwrap(), Launch::Shown));
    }

    #[test]
    fn a_silent_first_instance_is_reported() {
        let name = name("muda");
        let running = first(&name);
        let again = || launch(&name, "1.0.0", false, SHORT);
        assert!(matches!(again(), Launch::Blocked(NOT_RESPONDING)));
        // Uma resposta atrasada não vale para o pedido seguinte.
        running.answer();
        assert!(matches!(again(), Launch::Blocked(NOT_RESPONDING)));
    }

    #[test]
    fn another_version_is_reported_without_asking() {
        let name = name("versao");
        let mut running = first(&name);
        let asked = requests(&mut running);
        let other = || launch(&name, "2.0.0", false, SHORT);
        assert!(matches!(other(), Launch::Blocked(OTHER_VERSION)));
        assert!(matches!(other(), Launch::Blocked(OTHER_VERSION)));
        assert!(asked.recv_timeout(SHORT).is_err());
        // Quem foi barrado não fica ocupando o lugar.
        drop(running);
        assert!(matches!(other(), Launch::Proceed(_)));
    }

    #[test]
    fn the_updated_version_takes_over() {
        let name = name("troca");
        let old = first(&name);
        let Launch::Proceed(new) = launch(&name, "2.0.0", true, SHORT) else {
            panic!("a versão nova não abriu");
        };
        drop(old);
        let again = launch(&name, "2.0.0", false, SHORT);
        assert!(matches!(again, Launch::Blocked(NOT_RESPONDING)));
        drop(new);
    }

    #[test]
    fn the_updater_argument_cannot_open_another_copy_of_the_same_version() {
        let name = name("atualizada");
        let mut running = first(&name);
        let asked = requests(&mut running);
        let second = std::thread::spawn(move || launch(&name, "1.0.0", true, LONG));
        asked.recv_timeout(LONG).expect("a segunda abertura devia pedir a janela existente");
        running.answer();
        assert!(matches!(second.join().unwrap(), Launch::Shown));
    }

    #[test]
    fn closing_while_answering_allows_the_waiting_opening_to_proceed() {
        let name = name("fecha-enquanto-abre");
        let mut running = first(&name);
        let asked = requests(&mut running);
        let second = std::thread::spawn(move || launch(&name, "1.0.0", false, SHORT));
        asked.recv_timeout(LONG).expect("o pedido não chegou");
        drop(running);
        assert!(matches!(second.join().unwrap(), Launch::Proceed(_)));
    }

    #[test]
    fn the_new_version_does_not_consume_the_old_versions_window_requests() {
        let name = name("em-atualizacao");
        let old = first(&name);
        let Launch::Proceed(new) = launch(&name, "2.0.0", true, LONG) else {
            panic!("a versão nova não abriu");
        };
        unsafe { SetEvent(old.show.0) }.unwrap();
        assert_eq!(
            unsafe { WaitForSingleObject(new.show.0, 0) },
            windows::Win32::Foundation::WAIT_TIMEOUT
        );
        assert_eq!(unsafe { WaitForSingleObject(old.show.0, 0) }, WAIT_OBJECT_0);
    }

    #[test]
    fn unexpected_windows_errors_cannot_leave_instance_protection_disabled() {
        let name = name("nome-ocupado");
        let existing = HSTRING::from(format!("{name}.aberto"));
        let _wrong_object = Handle(unsafe { CreateEventW(None, false, false, &existing) }.unwrap());
        assert!(matches!(launch(&name, "1.0.0", false, SHORT), Launch::Unavailable(_)));
    }

    #[test]
    fn closing_frees_the_name() {
        let name = name("livre");
        let mut running = first(&name);
        let _asked = requests(&mut running);
        drop(running);
        drop(first(&name));
    }
}
