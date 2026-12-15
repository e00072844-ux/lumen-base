//! Recetas en Código de Lumen (Ctrl+Mayús+R): usarlas, probar la que se está
//! editando y crear recetas nuevas, a mano o con BIA. Lo común (formato,
//! lista, la orden) está en `crate::recetas`.

use super::Ventana;
use crate::recetas::{self, Lenguaje, Receta};
use crate::terminal::paleta::Elemento;
use std::path::{Path, PathBuf};
use gtk::prelude::*;
use std::rc::Rc;

impl Ventana {
    fn carpeta_recetas_proyecto(&self) -> Option<PathBuf> {
        self.raiz().map(|r| recetas::carpeta_proyecto(&r))
    }

    /// Ctrl+Mayús+R: las recetas y lo que se puede hacer con ellas.
    pub(super) fn menu_recetas(self: &Rc<Self>) {
        let mut v: Vec<Elemento> = Vec::new();
        let mut accion = |titulo: &str, detalle: &str, icono: &'static str, grupo: u8, f: Rc<dyn Fn(&Rc<Ventana>)>| {
            let w = Rc::downgrade(self);
            v.push(Elemento {
                titulo: titulo.into(),
                detalle: detalle.into(),
                atajo: String::new(),
                icono,
                grupo,
                solo_buscando: false,
                hacer: Rc::new(move || {
                    if let Some(v) = w.upgrade() {
                        f(&v);
                    }
                }),
            });
        };
        if self.receta_actual().is_some() {
            accion("Probar esta receta", "Guarda el archivo y la ejecuta en la terminal de abajo", "media-playback-start-symbolic", 0, Rc::new(|v| v.probar_receta_actual()));
        }
        let proyecto = self.carpeta_recetas_proyecto();
        for r in recetas::todas(proyecto.as_deref()) {
            let detalle = if r.descripcion.is_empty() { r.ruta.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default() } else { r.descripcion.clone() };
            let titulo = if r.de_proyecto { format!("{} (proyecto)", r.nombre) } else { r.nombre.clone() };
            accion(&titulo, &detalle, "system-run-symbolic", 1, Rc::new(move |v| v.usar_receta(&r)));
        }
        accion("Nueva receta vacía…", "Una plantilla de bash o Python para escribirla tú", "document-new-symbolic", 2, Rc::new(|v| v.nueva_receta_vacia()));
        accion("Editar una receta…", "Abre el archivo de una receta", "document-edit-symbolic", 2, Rc::new(|v| v.elegir_receta_para_editar()));
        accion("Abrir la carpeta de recetas", &crate::terminal::situacion::ruta_bonita(&recetas::carpeta_global().to_string_lossy()), "folder-open-symbolic", 2, Rc::new(|_| {
            crate::abrir_modo(&["archivos", &recetas::carpeta_global().to_string_lossy()]);
        }));
        self.paleta.poner_ayuda("¿Qué receta? (scripts para automatizar)");
        self.paleta.abrir_lista(v);
    }

    /// Pide los huecos y la ejecuta en la terminal de abajo.
    pub(super) fn usar_receta(self: &Rc<Self>, r: &Receta) {
        let orden0 = recetas::orden(r, &[]);
        if r.huecos.is_empty() {
            self.ejecutar_tarea(&orden0);
            return;
        }
        let campos = r.huecos.iter().map(|h| (h.pregunta.clone(), h.defecto.clone())).collect();
        let vars: Vec<String> = r.huecos.iter().map(|h| h.var.clone()).collect();
        let detalle = if r.descripcion.is_empty() { orden0 } else { r.descripcion.clone() };
        let w = Rc::downgrade(self);
        let r = r.clone();
        self.paleta.abrir_formulario(&r.nombre.clone(), &detalle, campos, "Ejecutar", false, move |valores, _| {
            let Some(v) = w.upgrade() else { return };
            let valores: Vec<(String, String)> = vars.iter().cloned().zip(valores.into_iter().map(|(_, x)| x)).collect();
            v.ejecutar_tarea(&recetas::orden(&r, &valores));
        });
    }

    /// La receta de la pestaña de delante, si lo es (está en una carpeta de
    /// recetas o lleva «# receta:» arriba).
    fn receta_actual(&self) -> Option<Receta> {
        let p = self.actual.borrow().clone()?;
        let ruta = p.doc.ruta()?;
        let b = &p.doc.buf;
        let texto = b.text(&b.start_iter(), &b.end_iter(), false).to_string();
        let r = recetas::leer(&ruta, &texto, false)?;
        let con_cabecera = texto.lines().take(15).any(|l| l.to_lowercase().contains("receta:"));
        (recetas::es_de_recetas(&ruta) || con_cabecera).then_some(r)
    }

    pub(super) fn probar_receta_actual(self: &Rc<Self>) {
        let Some(p) = self.actual.borrow().clone() else { return };
        let v = self.clone();
        gtk::glib::spawn_future_local(async move {
            if p.doc.buf.is_modified() && !v.guardar_pestana(&p, false).await {
                return;
            }
            match v.receta_actual() {
                Some(r) => v.usar_receta(&r),
                None => v.avisar("Esto no es una receta de bash o Python."),
            }
        });
    }

    fn elegir_receta_para_editar(self: &Rc<Self>) {
        let mut v = Vec::new();
        for r in recetas::todas(self.carpeta_recetas_proyecto().as_deref()) {
            let w = Rc::downgrade(self);
            let ruta = r.ruta.clone();
            v.push(Elemento {
                titulo: r.nombre.clone(),
                detalle: crate::terminal::situacion::ruta_bonita(&r.ruta.to_string_lossy()),
                atajo: if r.de_proyecto { "proyecto".into() } else { String::new() },
                icono: "document-edit-symbolic",
                grupo: 0,
                solo_buscando: false,
                hacer: Rc::new(move || {
                    if let Some(v) = w.upgrade() {
                        v.abrir(ruta.clone(), None);
                    }
                }),
            });
        }
        self.paleta.poner_ayuda("¿Qué receta quieres editar?");
        self.paleta.abrir_lista(v);
    }

    /// Los campos comunes de «nueva receta»: el lenguaje y, con proyecto,
    /// si es solo suya.
    fn campos_nueva(&self, primero: (&str, &str)) -> Vec<(String, String)> {
        let mut c = vec![(primero.0.to_string(), primero.1.to_string()), ("Lenguaje (bash o python)".into(), "bash".into())];
        if self.raiz().is_some() {
            c.push(("¿Solo para este proyecto? (sí/no)".into(), "no".into()));
        }
        c
    }

    /// Lee lo del formulario: (texto, lenguaje, carpeta donde va).
    fn leer_nueva(&self, valores: &[(String, String)]) -> Result<(String, Lenguaje, PathBuf), String> {
        let texto = valores.first().map(|(_, t)| t.trim().to_string()).unwrap_or_default();
        if texto.is_empty() {
            return Err("Hace falta escribir algo.".into());
        }
        let l = valores.get(1).map(|(_, t)| t.as_str()).unwrap_or("bash");
        let l = Lenguaje::de_texto(l).ok_or_else(|| format!("«{l}»: el lenguaje tiene que ser bash o python."))?;
        let solo_proyecto = valores.get(2).is_some_and(|(_, t)| matches!(t.trim().to_lowercase().as_str(), "sí" | "si" | "s" | "yes"));
        let dir = match (solo_proyecto, self.carpeta_recetas_proyecto()) {
            (true, Some(d)) => d,
            _ => recetas::carpeta_global(),
        };
        Ok((texto, l, dir))
    }

    pub(super) fn nueva_receta_vacia(self: &Rc<Self>) {
        let campos = self.campos_nueva(("Nombre de la receta", ""));
        let w = Rc::downgrade(self);
        self.paleta.abrir_formulario("Nueva receta", "Se crea con una plantilla y se abre para escribirla.", campos, "Crear", false, move |valores, _| {
            let Some(v) = w.upgrade() else { return };
            match v.leer_nueva(&valores) {
                Ok((nombre, l, dir)) => match crear_receta(&dir, &nombre, &recetas::plantilla(&nombre, "", l), l) {
                    Ok(ruta) => {
                        v.abrir(ruta, Some((3, 16)));
                        v.avisar("Receta nueva. Cuando esté, pruébala con Ctrl+Mayús+R → «Probar esta receta».");
                    }
                    Err(e) => v.avisar(&e),
                },
                Err(e) => v.avisar(&e),
            }
        });
    }

}

/// Escribe la receta en `dir` con un nombre de archivo libre y la hace ejecutable.
fn crear_receta(dir: &Path, nombre: &str, texto: &str, l: Lenguaje) -> Result<PathBuf, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("No pude crear {}: {e}", dir.display()))?;
    let ruta = recetas::ruta_libre(dir, &recetas::nombre_de_archivo_para(nombre), l.extension());
    std::fs::write(&ruta, texto).map_err(|e| format!("No pude escribir {}: {e}", ruta.display()))?;
    recetas::hacer_ejecutable(&ruta);
    Ok(ruta)
}

#[cfg(test)]
mod pruebas {
}
