//! Windows' Save As dialog with a list and a tick in it (`Services::pick_save_with`), on a thread
//! of its own: the window goes on drawing while it is open, as with the other file dialogs.

use std::sync::mpsc::{TryRecvError, channel};
use std::task::Poll;

use solidcraft_save_dialog::{Answer, Request};

/// The window its dialogs belong to.
pub fn owner(window: Option<&winit::window::Window>) -> Option<isize> {
    use raw_window_handle::{HasWindowHandle as _, RawWindowHandle};
    match window?.window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(handle) => Some(handle.hwnd.get()),
        _ => None,
    }
}

/// Shows the dialog as the future is first polled. An error is why Windows could not show it.
pub fn pick(request: Request) -> impl std::future::Future<Output = Result<Option<Answer>, String>> {
    let mut request = Some(request);
    let (send, receive) = channel();
    std::future::poll_fn(move |cx| {
        if let Some(request) = request.take() {
            let (send, waker) = (send.clone(), cx.waker().clone());
            let shown = std::thread::Builder::new().name("save dialog".into()).spawn(move || {
                let _ = send.send(solidcraft_save_dialog::ask(&request));
                waker.wake();
            });
            if let Err(e) = shown {
                return Poll::Ready(Err(e.to_string()));
            }
        }
        match receive.try_recv() {
            Ok(answer) => Poll::Ready(answer),
            Err(TryRecvError::Empty) => Poll::Pending,
            Err(e @ TryRecvError::Disconnected) => Poll::Ready(Err(e.to_string())),
        }
    })
}
