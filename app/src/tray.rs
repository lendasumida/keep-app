//! Ícone na bandeja, avisos e atalho global, numa janela invisível com thread própria.
//! São os recursos comuns do Windows: nada é instalado em outros programas.

use std::{
    cell::Cell,
    sync::{Arc, Mutex, mpsc},
    thread::JoinHandle,
};

use crate::hotkey::Hotkey;
use anyhow::{Context, Result, anyhow};
use windows::{
    Win32::{
        Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM},
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Input::KeyboardAndMouse::{
                HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, RegisterHotKey,
                UnregisterHotKey,
            },
            Shell::{
                NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_INFO, NIIF_NOSOUND, NIM_ADD,
                NIM_DELETE, NIM_MODIFY, NIN_BALLOONUSERCLICK, NOTIFYICONDATAW, Shell_NotifyIconW,
            },
            WindowsAndMessaging::*,
        },
    },
    core::{PCWSTR, w},
};

const HOTKEY_ID: i32 = 1;
const ICON_ID: u32 = 1;

const ICON_EVENT: u32 = WM_APP + 1;
const SET_STATE: u32 = WM_APP + 2;
const SET_HOTKEY: u32 = WM_APP + 3;
const NOTIFY: u32 = WM_APP + 4;

const MENU_TOGGLE: usize = 1;
const MENU_COPY: usize = 2;
const MENU_SHOW: usize = 3;
const MENU_QUIT: usize = 4;

/// O que a pessoa pediu pela bandeja ou pelo atalho.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    /// Iniciar ou parar a transmissão.
    Toggle,
    CopyLink,
    Show,
    Quit,
}

/// O que o menu pode oferecer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum State {
    SignedOut,
    #[default]
    Idle,
    Busy,
    Live,
}

impl State {
    fn from_code(code: usize) -> Self {
        match code {
            0 => Self::SignedOut,
            2 => Self::Busy,
            3 => Self::Live,
            _ => Self::Idle,
        }
    }

    fn code(self) -> usize {
        match self {
            Self::SignedOut => 0,
            Self::Idle => 1,
            Self::Busy => 2,
            Self::Live => 3,
        }
    }
}

type Message = Arc<Mutex<Option<String>>>;

pub struct Tray {
    window: isize,
    message: Message,
    thread: Option<JoinHandle<()>>,
}

impl Tray {
    /// `on_command` é chamado na thread da bandeja: deve só repassar o pedido.
    pub fn start(on_command: impl Fn(Command) + Send + 'static) -> Result<Self> {
        let message = Message::default();
        let (ready, started) = mpsc::channel();
        let shared = message.clone();
        let thread = std::thread::Builder::new()
            .name("tray".into())
            .spawn(move || run(Box::new(on_command), shared, ready))?;
        let window = started.recv().map_err(|_| anyhow!("a bandeja não respondeu"))??;
        Ok(Self { window, message, thread: Some(thread) })
    }

    pub fn set_state(&self, state: State) {
        self.post(SET_STATE, state.code());
    }

    /// Troca o atalho global, ou o desliga com `None`. `false` quando outro programa já
    /// usa a combinação.
    pub fn set_hotkey(&self, hotkey: Option<Hotkey>) -> bool {
        let keys = hotkey.map_or(0, pack);
        let result =
            unsafe { SendMessageW(self.window(), SET_HOTKEY, Some(WPARAM(keys)), Some(LPARAM(0))) };
        result.0 != 0
    }

    /// Mostra um aviso do Windows junto ao ícone.
    pub fn notify(&self, text: &str, silent: bool) {
        *self.message.lock().unwrap_or_else(|e| e.into_inner()) = Some(text.to_owned());
        self.post(NOTIFY, usize::from(silent));
    }

    fn window(&self) -> HWND {
        HWND(self.window as *mut _)
    }

    fn post(&self, message: u32, value: usize) {
        let posted =
            unsafe { PostMessageW(Some(self.window()), message, WPARAM(value), LPARAM(0)) };
        if let Err(error) = posted {
            log::debug!("bandeja sem resposta: {error}");
        }
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        self.post(WM_CLOSE, 0);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Estado da janela invisível. Os campos usam `Cell` porque o menu aberto reentra na
/// função da janela.
struct Inner {
    on_command: Box<dyn Fn(Command)>,
    message: Message,
    state: Cell<State>,
    icon: HICON,
    /// Mensagem que o Windows envia quando a barra de tarefas é recriada.
    taskbar_created: u32,
}

impl Inner {
    fn data(&self, window: HWND) -> NOTIFYICONDATAW {
        let mut data = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: window,
            uID: ICON_ID,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: ICON_EVENT,
            hIcon: self.icon,
            ..Default::default()
        };
        let tip = if self.state.get() == State::Live { "Keep: transmitindo" } else { "Keep" };
        copy_text(&mut data.szTip, tip);
        data
    }

    fn show_icon(&self, window: HWND) {
        if !unsafe { Shell_NotifyIconW(NIM_ADD, &self.data(window)) }.as_bool() {
            log::warn!("o ícone da bandeja não foi criado");
        }
    }

    fn show_menu(&self, window: HWND) -> Result<()> {
        /// Destrói o menu em qualquer saída, inclusive quando um `AppendMenuW` falha.
        struct MenuGuard(HMENU);
        impl Drop for MenuGuard {
            fn drop(&mut self) {
                unsafe {
                    let _ = DestroyMenu(self.0);
                }
            }
        }

        let state = self.state.get();
        let enabled = |on: bool| if on { MF_STRING } else { MF_STRING | MF_GRAYED };
        unsafe {
            let menu = MenuGuard(CreatePopupMenu()?);
            let toggle = if state == State::Live {
                w!("Parar transmissão")
            } else {
                w!("Iniciar transmissão")
            };
            let can_toggle = matches!(state, State::Idle | State::Live);
            AppendMenuW(menu.0, enabled(can_toggle), MENU_TOGGLE, toggle)?;
            AppendMenuW(menu.0, enabled(state == State::Live), MENU_COPY, w!("Copiar link"))?;
            AppendMenuW(menu.0, MF_SEPARATOR, 0, PCWSTR::null())?;
            AppendMenuW(menu.0, MF_STRING, MENU_SHOW, w!("Abrir Keep"))?;
            AppendMenuW(menu.0, MF_STRING, MENU_QUIT, w!("Sair"))?;
            let mut point = POINT::default();
            GetCursorPos(&mut point)?;
            // Sem isto o menu não fecha ao clicar fora dele.
            let _ = SetForegroundWindow(window);
            let chosen = TrackPopupMenu(
                menu.0,
                TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
                point.x,
                point.y,
                None,
                window,
                None,
            );
            // Recomendação do Windows (KB135788): sem isto o menu pode não reabrir no
            // próximo clique.
            let _ = PostMessageW(Some(window), WM_NULL, WPARAM(0), LPARAM(0));
            drop(menu);
            let command = match chosen.0 as usize {
                MENU_TOGGLE => Command::Toggle,
                MENU_COPY => Command::CopyLink,
                MENU_SHOW => Command::Show,
                MENU_QUIT => Command::Quit,
                _ => return Ok(()),
            };
            (self.on_command)(command);
        }
        Ok(())
    }

    fn handle(&self, window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> Option<isize> {
        match message {
            ICON_EVENT => match lparam.0 as u32 {
                WM_LBUTTONUP | NIN_BALLOONUSERCLICK => (self.on_command)(Command::Show),
                WM_RBUTTONUP => {
                    if let Err(error) = self.show_menu(window) {
                        log::warn!("menu da bandeja: {error:#}");
                    }
                }
                _ => {}
            },
            WM_HOTKEY if wparam.0 == HOTKEY_ID as usize => (self.on_command)(Command::Toggle),
            SET_STATE => {
                self.state.set(State::from_code(wparam.0));
                let _ = unsafe { Shell_NotifyIconW(NIM_MODIFY, &self.data(window)) };
            }
            SET_HOTKEY => {
                let ok = unsafe {
                    let _ = UnregisterHotKey(Some(window), HOTKEY_ID);
                    wparam.0 == 0 || {
                        let (modifiers, key) = unpack(wparam.0);
                        RegisterHotKey(Some(window), HOTKEY_ID, modifiers | MOD_NOREPEAT, key)
                            .is_ok()
                    }
                };
                return Some(isize::from(ok));
            }
            NOTIFY => {
                let text = self.message.lock().unwrap_or_else(|e| e.into_inner()).take();
                if let Some(text) = text {
                    let mut data = self.data(window);
                    data.uFlags |= NIF_INFO;
                    data.dwInfoFlags =
                        if wparam.0 == 0 { NIIF_INFO } else { NIIF_INFO | NIIF_NOSOUND };
                    copy_text(&mut data.szInfoTitle, "Keep");
                    copy_text(&mut data.szInfo, &text);
                    let _ = unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) };
                }
            }
            WM_DESTROY => unsafe {
                let _ = Shell_NotifyIconW(NIM_DELETE, &self.data(window));
                PostQuitMessage(0);
            },
            other if is_taskbar_created(other, self.taskbar_created) => self.show_icon(window),
            _ => return None,
        }
        Some(0)
    }
}

/// `registered` é 0 quando o Windows não registrou a mensagem; nesse caso nada vale.
fn is_taskbar_created(message: u32, registered: u32) -> bool {
    registered != 0 && message == registered
}

/// A combinação num só número, para atravessar a mensagem entre as threads. Nunca é
/// zero, porque toda tecla tem código.
fn pack(hotkey: Hotkey) -> usize {
    let mut modifiers = HOT_KEY_MODIFIERS(0);
    for (held, flag) in
        [(hotkey.ctrl, MOD_CONTROL), (hotkey.alt, MOD_ALT), (hotkey.shift, MOD_SHIFT)]
    {
        if held {
            modifiers |= flag;
        }
    }
    (modifiers.0 as usize) << 16 | usize::from(hotkey.code())
}

fn unpack(keys: usize) -> (HOT_KEY_MODIFIERS, u32) {
    (HOT_KEY_MODIFIERS((keys >> 16) as u32), (keys & 0xFFFF) as u32)
}

/// Copia um texto para um campo de tamanho fixo, cortando o que não couber.
fn copy_text(field: &mut [u16], text: &str) {
    let room = field.len() - 1;
    let mut used = 0;
    for character in text.chars() {
        if used + character.len_utf16() > room {
            break;
        }
        used += character.encode_utf16(&mut field[used..]).len();
    }
    field[used] = 0;
}

unsafe extern "system" fn procedure(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe {
        // Último aviso que a janela recebe: o estado dela deixa de ser acessível antes
        // de ser liberado.
        if message == WM_NCDESTROY {
            SetWindowLongPtrW(window, GWLP_USERDATA, 0);
            return DefWindowProcW(window, message, wparam, lparam);
        }
        let inner = GetWindowLongPtrW(window, GWLP_USERDATA) as *const Inner;
        // Vazio durante a criação da janela e depois do encerramento dela.
        if let Some(inner) = inner.as_ref() {
            // Um pânico não pode atravessar a função da janela: o Windows não o trata.
            let handled = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                inner.handle(window, message, wparam, lparam)
            }));
            match handled {
                Ok(Some(result)) => return LRESULT(result),
                Ok(None) => {}
                Err(_) => log::error!("falha interna na janela da bandeja"),
            }
        }
        DefWindowProcW(window, message, wparam, lparam)
    }
}

fn create_window() -> Result<(HWND, HICON)> {
    unsafe {
        let instance = HINSTANCE::from(GetModuleHandleW(None)?);
        let class = w!("KeepTray");
        // Registrar de novo falha sem consequência.
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(procedure),
            hInstance: instance,
            lpszClassName: class,
            ..Default::default()
        });
        // Janela comum, nunca mostrada: só ela recebe os avisos da barra de tarefas.
        let window = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            class,
            w!("Keep"),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(instance),
            None,
        )
        .context("a janela da bandeja não foi criada")?;
        // O ícone do executável é o recurso 1. `LR_SHARED`: o Windows é o dono do ícone e
        // o libera ao fechar o programa; nada precisa chamar `DestroyIcon`.
        let icon = LoadImageW(
            Some(instance),
            PCWSTR(std::ptr::without_provenance(1)),
            IMAGE_ICON,
            GetSystemMetrics(SM_CXSMICON),
            GetSystemMetrics(SM_CYSMICON),
            LR_DEFAULTCOLOR | LR_SHARED,
        )
        .map(|handle| HICON(handle.0))
        .or_else(|_| LoadIconW(None, IDI_APPLICATION));
        match icon {
            Ok(icon) => Ok((window, icon)),
            Err(error) => {
                let _ = DestroyWindow(window);
                Err(error.into())
            }
        }
    }
}

fn run(on_command: Box<dyn Fn(Command)>, message: Message, ready: mpsc::Sender<Result<isize>>) {
    let (window, icon) = match create_window() {
        Ok(created) => created,
        Err(error) => {
            let _ = ready.send(Err(error));
            return;
        }
    };
    let inner = Box::new(Inner {
        on_command,
        message,
        state: Cell::default(),
        icon,
        taskbar_created: unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) },
    });
    unsafe {
        // Um programa com mais privilégio que o Explorer só recebe `TaskbarCreated` se
        // a mensagem for liberada; sem ela o ícone não volta depois que o Explorer reinicia.
        if inner.taskbar_created != 0 {
            let _ = ChangeWindowMessageFilterEx(window, inner.taskbar_created, MSGFLT_ALLOW, None);
        }
        SetWindowLongPtrW(window, GWLP_USERDATA, &raw const *inner as isize);
    }
    inner.show_icon(window);
    let _ = ready.send(Ok(window.0 as isize));
    let mut next = MSG::default();
    // 0 encerra; -1 é erro.
    while unsafe { GetMessageW(&mut next, None, 0, 0) }.0 > 0 {
        unsafe {
            let _ = TranslateMessage(&next);
            DispatchMessageW(&next);
        }
    }
    unsafe {
        // `inner` é liberado ao sair: a janela não pode mais apontar para ele, mesmo que o
        // laço tenha terminado sem ela ser destruída (WM_QUIT vindo de fora, ou erro).
        SetWindowLongPtrW(window, GWLP_USERDATA, 0);
        if IsWindow(Some(window)).as_bool() {
            let _ = Shell_NotifyIconW(NIM_DELETE, &inner.data(window));
            let _ = DestroyWindow(window);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_texts_are_cut_without_splitting_characters() {
        let mut field = [1u16; 5];
        copy_text(&mut field, "ab😀cd");
        assert_eq!(String::from_utf16(&field[..4]).unwrap(), "ab😀");
        assert_eq!(field[4], 0);
        copy_text(&mut field, "abc😀");
        assert_eq!(field[..4], [97, 98, 99, 0]);
    }

    #[test]
    fn shortcuts_survive_the_trip_between_threads() {
        let (modifiers, key) = unpack(pack(Hotkey::default()));
        assert_eq!((modifiers, key), (MOD_CONTROL | MOD_SHIFT, 0x78));
        let alt = Hotkey::new(false, true, false, "Home").unwrap();
        assert_eq!(unpack(pack(alt)), (MOD_ALT, 0x24));
    }

    #[test]
    fn an_unregistered_taskbar_message_matches_nothing() {
        // Sem registro, o Windows devolve 0, que é `WM_NULL`: mensagem comum, enviada
        // por exemplo depois de fechar o menu.
        assert!(!is_taskbar_created(WM_NULL, 0));
        assert!(!is_taskbar_created(0xC123, 0));
        assert!(!is_taskbar_created(0xC123, 0xC124));
        assert!(is_taskbar_created(0xC123, 0xC123));
    }

    #[test]
    fn states_survive_the_trip_between_threads() {
        for state in [State::SignedOut, State::Idle, State::Busy, State::Live] {
            assert_eq!(State::from_code(state.code()), state);
        }
    }
}
