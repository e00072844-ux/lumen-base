//! Avisos de discos USB y externos (lo que era NEURAL//USB): al conectar uno
//! sale un aviso con lo que lleva y dos botones, «Abrir» (lo monta y abre
//! Archivos ahí) y «Expulsar» (desmonta, cierra LUKS y lo apaga). Al quitarlo,
//! un aviso pasajero. Los discos que ya estaban al arrancar no avisan.
//!
//! Se vigila el disco entero (la unidad de UDisks), no sus particiones: así
//! formatear o reparticionar en Disco no se confunde con desenchufar.
//! `LUMEN_USB_LOOP=1` trata también los discos loop como externos (pruebas).

use crate::disco_motor::{Disco, Discos, Volumen, tam_txt};
use crate::notif::{Avisos, Nuevo};
use gtk::glib;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::Duration;

const APP: &str = "Discos";
const ICONO: &str = "drive-removable-media";
/// Tiempo para que UDisks vea particiones y sistemas de archivos.
const ESPERA: Duration = Duration::from_millis(1500);
/// Un aviso con botones dura más que uno normal.
const EN_PANTALLA_MS: i32 = 15000;

struct Vigia {
    discos: Discos,
    avisos: Rc<Avisos>,
    /// unidad → nombre, para el aviso al quitarlo.
    conocidos: RefCell<HashMap<String, String>>,
    pendientes: RefCell<HashSet<String>>,
    /// Expulsados desde el aviso: al desaparecer ya se dijo «Listo para quitar».
    expulsados: RefCell<HashSet<String>>,
    /// unidad → aviso «conectado» con botones, que sobra si se quita.
    abiertos: RefCell<HashMap<String, u32>>,
}

fn clave(d: &Disco) -> String {
    if d.unidad.is_empty() || d.unidad == "/" { d.ruta.clone() } else { d.unidad.clone() }
}

fn nombre(d: &Disco) -> String {
    let m = d.modelo.trim();
    if m.is_empty() { "Disco externo".into() } else { m.to_string() }
}

fn externos(discos: &Discos) -> Vec<Disco> {
    let loops = std::env::var_os("LUMEN_USB_LOOP").is_some();
    discos
        .discos()
        .into_iter()
        .filter(|d| !d.protegido && (d.externo() || (loops && d.bus == "loop")))
        .collect()
}

/// Volúmenes del disco con algo dentro (particiones o el disco sin tabla).
fn volumenes(d: &Disco) -> Vec<&Volumen> {
    d.particiones
        .iter()
        .chain(d.contenido.iter())
        .filter(|v| !v.tipo.is_empty())
        .collect()
}

fn linea(v: &Volumen, tam_disco: u64) -> String {
    let tam = v.parte.as_ref().map(|p| p.tam).unwrap_or(tam_disco);
    let a = v.activo();
    let nombre = if !a.etiqueta.is_empty() { a.etiqueta.clone() } else { v.nombre_corto().to_string() };
    let tipo = if v.cifrado {
        if v.abierto.is_some() { "cifrado, abierto".to_string() } else { "cifrado".to_string() }
    } else {
        v.tipo.clone()
    };
    let donde = a.puntos.first().map(|p| format!(" · en {p}")).unwrap_or_default();
    format!("{nombre} · {} · {tipo}{donde}", tam_txt(tam))
}

pub fn montar(avisos: &Rc<Avisos>) {
    let (discos, cambios) = match Discos::nuevo() {
        Ok(x) => x,
        Err(e) => {
            eprintln!("lumen: avisos de USB apagados: {e}");
            return;
        }
    };
    let conocidos = externos(&discos).iter().map(|d| (clave(d), nombre(d))).collect();
    let yo = Rc::new(Vigia {
        discos,
        avisos: avisos.clone(),
        conocidos: RefCell::new(conocidos),
        pendientes: RefCell::default(),
        expulsados: RefCell::default(),
        abiertos: RefCell::default(),
    });
    glib::spawn_future_local(async move {
        while cambios.recv().await.is_ok() {
            yo.cambio();
        }
    });
}

impl Vigia {
    fn cambio(self: &Rc<Self>) {
        let actuales: HashMap<String, String> = externos(&self.discos).iter().map(|d| (clave(d), nombre(d))).collect();
        let quitados: Vec<String> = {
            let conocidos = self.conocidos.borrow();
            conocidos.keys().filter(|k| !actuales.contains_key(*k)).cloned().collect()
        };
        let nuevos: Vec<String> = {
            let conocidos = self.conocidos.borrow();
            actuales.keys().filter(|k| !conocidos.contains_key(*k)).cloned().collect()
        };
        let avisar = crate::ajustes::actual().aviso_usb;
        for k in &quitados {
            if let Some(id) = self.abiertos.borrow_mut().remove(k) {
                self.avisos.retirar(id);
            }
            let nombre = self.conocidos.borrow().get(k).cloned().unwrap_or_default();
            if !self.expulsados.borrow_mut().remove(k) && avisar {
                self.aviso("USB retirado", &nombre, &[], true, false, None);
            }
        }
        // Se conservan los nombres de antes (al expulsar, el modelo puede borrarse).
        {
            let mut conocidos = self.conocidos.borrow_mut();
            conocidos.retain(|k, _| actuales.contains_key(k));
            for (k, n) in actuales {
                conocidos.entry(k).or_insert(n);
            }
        }
        if !avisar {
            return;
        }
        for k in nuevos {
            if !self.pendientes.borrow_mut().insert(k.clone()) {
                continue;
            }
            let yo = self.clone();
            glib::timeout_add_local_once(ESPERA, move || {
                yo.pendientes.borrow_mut().remove(&k);
                yo.nuevo(&k);
            });
        }
    }

    fn aviso(
        self: &Rc<Self>,
        titulo: &str,
        cuerpo: &str,
        botones: &[(&str, &str)],
        pasajero: bool,
        urgente: bool,
        al_pulsar: Option<Rc<dyn Fn(&str)>>,
    ) -> u32 {
        self.avisos.avisar(
            Nuevo {
                app: APP,
                icono: ICONO,
                titulo,
                cuerpo,
                botones,
                pasajero,
                urgente,
                caduca: if botones.is_empty() { -1 } else { EN_PANTALLA_MS },
            },
            al_pulsar,
        )
    }

    fn disco(&self, k: &str) -> Option<Disco> {
        externos(&self.discos).into_iter().find(|d| clave(d) == k)
    }

    fn nuevo(self: &Rc<Self>, k: &str) {
        // Lo quitaron antes de que acabara la espera.
        let Some(d) = self.disco(k) else { return };
        let titulo = if d.bus == "usb" { "USB conectado" } else { "Disco conectado" };
        let vols = volumenes(&d);
        let (k, k2) = (k.to_string(), k.to_string());
        let yo = Rc::downgrade(self);
        let al_pulsar: Rc<dyn Fn(&str)> = Rc::new(move |boton: &str| {
            let Some(yo) = yo.upgrade() else { return };
            match boton {
                "expulsar" => yo.expulsar(&k),
                "disco" => crate::abrir_modo(&["disco"]),
                _ => yo.abrir(&k),
            }
        });
        if vols.is_empty() {
            let cuerpo = format!("{} · {} · sin formato reconocible", nombre(&d), tam_txt(d.tam));
            let id = self.aviso(titulo, &cuerpo, &[("disco", "Abrir en Disco")], false, false, Some(al_pulsar));
            self.abiertos.borrow_mut().insert(k2, id);
            return;
        }
        let mut cuerpo = vec![format!("{} · {}", nombre(&d), tam_txt(d.tam))];
        cuerpo.extend(vols.iter().map(|v| linea(v, d.tam)));
        let id = self.aviso(
            titulo,
            &cuerpo.join("\n"),
            &[("abrir", "Abrir"), ("expulsar", "Expulsar")],
            false,
            false,
            Some(al_pulsar),
        );
        self.abiertos.borrow_mut().insert(k2, id);
    }

    /// Lo abre en Archivos; si no está montado, lo monta antes. Lo cifrado
    /// sin abrir va a Disco, que pide la clave.
    fn abrir(self: &Rc<Self>, k: &str) {
        let Some(d) = self.disco(k) else { return };
        let vols = volumenes(&d);
        if let Some(p) = vols.iter().find_map(|v| v.activo().puntos.first().cloned()) {
            crate::abrir_modo(&["archivos", &p]);
            return;
        }
        let Some(v) = vols.iter().map(|v| v.activo()).find(|v| !v.cifrado && v.uso_id == "filesystem") else {
            crate::abrir_modo(&["disco"]);
            return;
        };
        let (ruta, etiqueta) = (v.ruta.clone(), if v.etiqueta.is_empty() { v.nombre_corto().to_string() } else { v.etiqueta.clone() });
        let yo = self.clone();
        glib::spawn_future_local(async move {
            match yo.discos.montar(&ruta).await {
                Ok(p) => crate::abrir_modo(&["archivos", &p]),
                Err(e) => {
                    yo.aviso("No se pudo montar", &format!("{etiqueta}: {e}"), &[], false, true, None);
                }
            }
        });
    }

    fn expulsar(self: &Rc<Self>, k: &str) {
        let nombre = self.conocidos.borrow().get(k).cloned().unwrap_or_default();
        let Some(d) = self.disco(k) else { return };
        // Los loop (solo en pruebas) no tienen unidad: se desmontan y ya.
        let montados: Vec<String> = if d.unidad.is_empty() || d.unidad == "/" {
            volumenes(&d).iter().filter(|v| !v.puntos.is_empty()).map(|v| v.ruta.clone()).collect()
        } else {
            Vec::new()
        };
        let (yo, k) = (self.clone(), k.to_string());
        glib::spawn_future_local(async move {
            let r = if d.unidad.is_empty() || d.unidad == "/" {
                let mut r = Ok(());
                for m in &montados {
                    r = r.and(yo.discos.desmontar(m).await);
                }
                r
            } else {
                yo.discos.expulsar(&d.unidad).await
            };
            match r {
                Ok(()) => {
                    yo.expulsados.borrow_mut().insert(k.clone());
                    yo.aviso("Listo para quitar", &nombre, &[], true, false, None);
                }
                Err(e) => {
                    yo.aviso("No se pudo expulsar", &e, &[], false, true, None);
                }
            }
        });
    }
}
