//! Conexión con niri: flujo de eventos y acciones.

use niri_ipc::socket::Socket;
use niri_ipc::state::{EventStreamState, EventStreamStatePart};
use niri_ipc::{Action, Event, Request, Response, WorkspaceReferenceArg};
use std::time::Duration;

pub type Estado = EventStreamState;

/// Lee los eventos de niri en un hilo aparte; se reconecta si niri se
/// reinicia o si la conexión se queda sin respuesta.
pub fn escuchar() -> async_channel::Receiver<Event> {
    let (tx, rx) = async_channel::unbounded();
    std::thread::spawn(move || {
        loop {
            match flujo_de_eventos(&tx) {
                // El receptor ya no existe: la interfaz se está cerrando.
                Ok(()) => return,
                Err(e) => eprintln!("lumen: eventos de niri: {e}; reintento"),
            }
            std::thread::sleep(Duration::from_secs(2));
        }
    });
    rx
}

/// Pide el flujo de eventos y los va entregando. Solo vuelve con `Ok` si
/// nadie los escucha ya; cualquier corte es un `Err` y se reintenta.
fn flujo_de_eventos(tx: &async_channel::Sender<Event>) -> std::io::Result<()> {
    use std::io::{BufRead, BufReader, Error, Write};
    let ruta = std::env::var_os("NIRI_SOCKET").ok_or_else(|| Error::other("falta NIRI_SOCKET"))?;
    let mut flujo = std::os::unix::net::UnixStream::connect(ruta)?;
    // La respuesta a la petición llega enseguida; si no llega, mejor volver a
    // conectar que quedarse esperando para siempre.
    flujo.set_read_timeout(Some(Duration::from_secs(4)))?;
    flujo.write_all(b"\"EventStream\"\n")?;
    let mut lector = BufReader::new(flujo);
    let mut linea = String::new();
    lector.read_line(&mut linea)?;
    match serde_json::from_str::<niri_ipc::Reply>(&linea) {
        Ok(Ok(Response::Handled)) => {}
        _ => return Err(Error::other(format!("respuesta inesperada: {}", linea.trim()))),
    }
    // A partir de aquí lo normal es esperar mucho entre un evento y otro.
    lector.get_ref().set_read_timeout(None)?;
    loop {
        linea.clear();
        if lector.read_line(&mut linea)? == 0 {
            return Err(Error::other("niri cerró la conexión"));
        }
        // Un evento que esta versión no conoce se salta, no corta el flujo.
        if let Ok(evento) = serde_json::from_str::<Event>(&linea)
            && tx.send_blocking(evento).is_err()
        {
            return Ok(());
        }
    }
}

pub fn aplicar(estado: &mut Estado, ev: Event) {
    estado.apply(ev);
}

pub fn accion(a: Action) {
    std::thread::spawn(move || {
        if let Ok(mut s) = Socket::connect() {
            let _ = s.send(Request::Action(a));
        }
    });
}

pub fn ir_a_escritorio(id: u64) {
    accion(Action::FocusWorkspace {
        reference: WorkspaceReferenceArg::Id(id),
    });
}

pub fn escritorio_vecino(abajo: bool) {
    accion(if abajo {
        Action::FocusWorkspaceDown {}
    } else {
        Action::FocusWorkspaceUp {}
    });
}

pub fn salir() {
    accion(Action::Quit {
        skip_confirmation: true,
    });
}

pub fn enfocar(id: u64) {
    accion(Action::FocusWindow { id });
}

pub fn cerrar(id: u64) {
    accion(Action::CloseWindow { id: Some(id) });
}
