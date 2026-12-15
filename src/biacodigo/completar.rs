//! Autocompletado y hover con el servidor del lenguaje, metidos en las
//! piezas de GtkSourceView: un `CompletionProvider` (el menú que sale al
//! escribir, o con Ctrl+Espacio) y un `HoverProvider` (el globo al dejar el
//! ratón quieto sobre un nombre: su tipo, su documentación y, si la línea
//! tiene un error, el error).

use super::lenguaje::{aplicar_en_buffer, iter_de, lsp_sincronizar, pos_de};
use super::lsp::{self, Edicion};
use super::{Pestana, Ventana};
use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{gio, glib, pango};
use serde_json::{Value, json};
use sourceview5::prelude::*;
use std::cell::RefCell;
use std::rc::{Rc, Weak};
use std::time::Duration;

/// Una propuesta del servidor, ya leída.
#[derive(Clone, Debug, Default)]
pub struct Item {
    pub etiqueta: String,
    pub detalle: String,
    pub tipo: u64,
    pub filtro: String,
    pub orden: String,
    pub insertar: String,
    pub snippet: bool,
    pub edicion: Option<Edicion>,
    pub extra: Vec<Edicion>,
    /// El JSON tal cual, para `completionItem/resolve`.
    pub crudo: Value,
}

impl Item {
    fn de(v: &Value) -> Option<Item> {
        let etiqueta = v.get("label")?.as_str()?.to_string();
        let s = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
        let mut detalle = s("detail").unwrap_or_default();
        if let Some(d) = v.pointer("/labelDetails/description").and_then(Value::as_str)
            && detalle.is_empty()
        {
            detalle = d.to_string();
        }
        let edicion = v.get("textEdit").and_then(|t| {
            // TextEdit o InsertReplaceEdit (se usa «insert»).
            let r = t.get("range").or(t.get("insert"))?;
            Some(Edicion {
                desde: lsp::Pos::de(r.get("start")?)?,
                hasta: lsp::Pos::de(r.get("end")?)?,
                texto: t.get("newText")?.as_str()?.to_string(),
            })
        });
        let insertar = edicion.as_ref().map(|e| e.texto.clone()).or(s("insertText")).unwrap_or_else(|| etiqueta.clone());
        Some(Item {
            filtro: s("filterText").unwrap_or_else(|| etiqueta.clone()),
            orden: s("sortText").unwrap_or_else(|| etiqueta.clone()),
            tipo: v.get("kind").and_then(Value::as_u64).unwrap_or(0),
            snippet: v.get("insertTextFormat").and_then(Value::as_u64) == Some(2),
            extra: v.get("additionalTextEdits").and_then(Value::as_array).map(|a| a.iter().filter_map(Edicion::de).collect()).unwrap_or_default(),
            insertar,
            edicion,
            detalle,
            etiqueta,
            crudo: v.clone(),
        })
    }
}

/// La letra y su color de cada clase de propuesta (CompletionItemKind).
fn letra(tipo: u64) -> (&'static str, &'static str) {
    match tipo {
        2 | 3 | 4 => ("ƒ", "#c678dd"),
        5 | 10 => ("c", "#62a0ea"),
        6 | 21 => ("v", "#62a0ea"),
        7 | 8 | 22 | 25 => ("T", "#e5c07b"),
        9 => ("m", "#57d38c"),
        13 | 20 => ("E", "#e5c07b"),
        14 => ("k", "#9a9aa2"),
        15 => ("s", "#9a9aa2"),
        _ => ("·", "#9a9aa2"),
    }
}

// ── Propuesta (GObject) ─────────────────────────────────────────────────────

mod imp_propuesta {
    use super::*;

    #[derive(Default)]
    pub struct Propuesta {
        pub item: RefCell<Item>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Propuesta {
        const NAME: &'static str = "LumenPropuestaLsp";
        type Type = super::Propuesta;
        type Interfaces = (sourceview5::CompletionProposal,);
    }

    impl ObjectImpl for Propuesta {}
    impl sourceview5::subclass::prelude::CompletionProposalImpl for Propuesta {}
}

glib::wrapper! {
    pub struct Propuesta(ObjectSubclass<imp_propuesta::Propuesta>) @implements sourceview5::CompletionProposal;
}

impl Propuesta {
    fn nueva(item: Item) -> Self {
        let p: Propuesta = glib::Object::new();
        *p.imp().item.borrow_mut() = item;
        p
    }
    fn item(&self) -> Item {
        self.imp().item.borrow().clone()
    }
}

// ── Proveedor de autocompletado ─────────────────────────────────────────────

mod imp_completar {
    use super::*;
    use sourceview5::subclass::prelude::*;
    use std::future::Future;
    use std::pin::Pin;

    #[derive(Default)]
    pub struct Completar {
        pub(in crate::biacodigo) pestana: RefCell<Weak<Pestana>>,
        pub filtro: RefCell<Option<gtk::CustomFilter>>,
        pub orden: RefCell<Option<gtk::CustomSorter>>,
        pub palabra: Rc<RefCell<String>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Completar {
        const NAME: &'static str = "LumenCompletarLsp";
        type Type = super::Completar;
        type Interfaces = (sourceview5::CompletionProvider,);
    }

    impl ObjectImpl for Completar {}

    impl CompletionProviderImpl for Completar {
        fn title(&self) -> Option<glib::GString> {
            Some("Servidor del lenguaje".into())
        }

        fn priority(&self, _: &sourceview5::CompletionContext) -> i32 {
            100
        }

        fn is_trigger(&self, _: &gtk::TextIter, c: char) -> bool {
            let Some(p) = self.pestana.borrow().upgrade() else { return false };
            p.lsp.cliente().is_some_and(|(c2, _)| c2.disparadores().contains(&c))
        }

        fn populate_future(&self, ctx: &sourceview5::CompletionContext) -> Pin<Box<dyn Future<Output = Result<gio::ListModel, glib::Error>>>> {
            let p = self.pestana.borrow().upgrade();
            let ctx = ctx.clone();
            let palabra = self.palabra.clone();
            let obj = self.obj().clone();
            Box::pin(async move {
                let falla = || glib::Error::new(gio::IOErrorEnum::NotSupported, "sin servidor");
                let p = p.ok_or_else(falla)?;
                let (c, uri) = p.lsp.cliente().ok_or_else(falla)?;
                lsp_sincronizar(&p);
                let buf = &p.doc.buf;
                let cursor = buf.iter_at_mark(&buf.get_insert());
                let pos = pos_de(&cursor, c.utf8.get());
                // ¿Lo abrió un «.» o «::»?
                let inicio = ctx.bounds().map(|b| b.0).unwrap_or(cursor);
                let mut antes = inicio;
                let disparo = if antes.backward_char() && c.disparadores().contains(&antes.char()) { Some(antes.char()) } else { None };
                let contexto = match disparo {
                    Some(ch) => json!({"triggerKind": 2, "triggerCharacter": ch.to_string()}),
                    None => json!({"triggerKind": 1}),
                };
                // Si llega un cambio del texto mientras tanto, el servidor
                // cancela («content modified»): se vuelve a pedir.
                let mut intento = 0;
                let r = loop {
                    lsp_sincronizar(&p);
                    let buf = &p.doc.buf;
                    let pos = pos_de(&buf.iter_at_mark(&buf.get_insert()), c.utf8.get());
                    let r = c
                        .pedir_con_tope(
                            "textDocument/completion",
                            json!({"textDocument": {"uri": uri}, "position": {"line": pos.linea, "character": pos.col}, "context": contexto}),
                            Duration::from_secs(5),
                        )
                        .await;
                    match r {
                        Err(e) if e == lsp::REINTENTAR && intento < 3 => intento += 1,
                        r => break r.map_err(|e| glib::Error::new(gio::IOErrorEnum::Failed, &e))?,
                    }
                };
                let _ = pos;
                let lista = match &r {
                    Value::Array(a) => a.clone(),
                    Value::Object(_) => r.get("items").and_then(Value::as_array).cloned().unwrap_or_default(),
                    _ => Vec::new(),
                };
                let mut items: Vec<Item> = lista.iter().filter_map(Item::de).collect();
                items.sort_by(|a, b| a.orden.cmp(&b.orden));
                items.truncate(400);
                let almacen = gio::ListStore::new::<Propuesta>();
                for i in items {
                    almacen.append(&Propuesta::nueva(i));
                }
                *palabra.borrow_mut() = ctx.word().to_lowercase();
                let pal = palabra.clone();
                let filtro = gtk::CustomFilter::new(move |o| {
                    let Some(p) = o.downcast_ref::<Propuesta>() else { return false };
                    let w = pal.borrow();
                    w.is_empty() || sourceview5::Completion::fuzzy_match(Some(&p.imp().item.borrow().filtro), &w).is_some()
                });
                // Lo que mejor encaja con lo escrito, primero; a igualdad, el
                // orden del servidor (sortText).
                let pal = palabra.clone();
                let nota = move |o: &glib::Object| -> u32 {
                    let w = pal.borrow();
                    o.downcast_ref::<Propuesta>()
                        .and_then(|p| sourceview5::Completion::fuzzy_match(Some(&p.imp().item.borrow().filtro), &w))
                        .unwrap_or(u32::MAX)
                };
                let orden = gtk::CustomSorter::new(move |a, b| {
                    let (x, y) = (nota(a), nota(b));
                    let ia = a.downcast_ref::<Propuesta>().map(|p| p.imp().item.borrow().orden.clone()).unwrap_or_default();
                    let ib = b.downcast_ref::<Propuesta>().map(|p| p.imp().item.borrow().orden.clone()).unwrap_or_default();
                    x.cmp(&y).then(ia.cmp(&ib)).into()
                });
                *obj.imp().filtro.borrow_mut() = Some(filtro.clone());
                *obj.imp().orden.borrow_mut() = Some(orden.clone());
                let m = gtk::FilterListModel::new(Some(almacen), Some(filtro));
                Ok(gtk::SortListModel::new(Some(m), Some(orden)).upcast())
            })
        }

        fn refilter(&self, ctx: &sourceview5::CompletionContext, _: &gio::ListModel) {
            *self.palabra.borrow_mut() = ctx.word().to_lowercase();
            if let Some(f) = self.filtro.borrow().as_ref() {
                f.changed(gtk::FilterChange::Different);
            }
            if let Some(o) = self.orden.borrow().as_ref() {
                o.changed(gtk::SorterChange::Different);
            }
        }

        fn display(&self, ctx: &sourceview5::CompletionContext, prop: &sourceview5::CompletionProposal, cell: &sourceview5::CompletionCell) {
            let Some(p) = prop.downcast_ref::<Propuesta>() else { return };
            let i = p.item();
            match cell.column() {
                // Una letra de color (con un widget aquí el menú medía 0 de ancho).
                sourceview5::CompletionColumn::Icon => {
                    let (t, color) = letra(i.tipo);
                    cell.set_markup(&format!("<span foreground=\"{color}\" weight=\"bold\" font_family=\"monospace\">{t}</span>"));
                }
                sourceview5::CompletionColumn::TypedText => {
                    let w = ctx.word().to_lowercase();
                    match sourceview5::Completion::fuzzy_highlight(&i.etiqueta, &w) {
                        Some(attrs) if !w.is_empty() => cell.set_text_with_attributes(&i.etiqueta, &attrs),
                        _ => cell.set_text(Some(&i.etiqueta)),
                    }
                }
                sourceview5::CompletionColumn::After => {
                    let d: String = i.detalle.lines().next().unwrap_or("").chars().take(60).collect();
                    cell.set_text(Some(&d));
                }
                _ => cell.set_text(None),
            }
        }

        fn activate(&self, ctx: &sourceview5::CompletionContext, prop: &sourceview5::CompletionProposal) {
            let (Some(p), Some(prop)) = (self.pestana.borrow().upgrade(), prop.downcast_ref::<Propuesta>()) else { return };
            let Some((c, _)) = p.lsp.cliente() else { return };
            let i = prop.item();
            let utf8 = c.utf8.get();
            let buf = &p.doc.buf;
            let cursor = buf.iter_at_mark(&buf.get_insert());
            // Desde dónde se sustituye: lo que dijo el servidor, o la palabra.
            let desde = match &i.edicion {
                Some(e) => iter_de(buf.upcast_ref(), e.desde, utf8),
                None => ctx.bounds().map(|b| b.0).unwrap_or(cursor),
            };
            let (texto, sel) = if i.snippet { lsp::expandir_snippet(&i.insertar) } else { (i.insertar.clone(), None) };
            buf.begin_user_action();
            let inicio = desde.offset().min(cursor.offset());
            let mut a = buf.iter_at_offset(inicio);
            let mut b = buf.iter_at_mark(&buf.get_insert());
            // Lo que quede de la palabra delante del cursor también se sustituye.
            while !b.is_end() && (b.char().is_alphanumeric() || b.char() == '_') {
                b.forward_char();
            }
            buf.delete(&mut a, &mut b);
            let mut a = buf.iter_at_offset(inicio);
            buf.insert(&mut a, &texto);
            let fin = inicio + texto.chars().count() as i32;
            match sel {
                Some((x, y)) => buf.select_range(&buf.iter_at_offset(inicio + x as i32), &buf.iter_at_offset(inicio + y as i32)),
                None => buf.place_cursor(&buf.iter_at_offset(fin)),
            }
            buf.end_user_action();
            // Lo de más (un «use» arriba, por ejemplo): ya, o preguntándolo.
            if !i.extra.is_empty() {
                aplicar_en_buffer(buf.upcast_ref(), &i.extra, utf8);
            } else if c.capacidades.borrow().pointer("/completionProvider/resolveProvider").and_then(Value::as_bool) == Some(true) {
                let (wp, crudo) = (Rc::downgrade(&p), i.crudo.clone());
                let version = p.lsp.version();
                glib::spawn_future_local(async move {
                    let Ok(r) = c.pedir("completionItem/resolve", crudo).await else { return };
                    let Some(p) = wp.upgrade() else { return };
                    let extra: Vec<Edicion> = r.get("additionalTextEdits").and_then(Value::as_array).map(|a| a.iter().filter_map(Edicion::de).collect()).unwrap_or_default();
                    // Solo si van antes de donde se escribió (las posiciones siguen valiendo).
                    let antes = extra.iter().all(|e| (e.hasta.linea as i32) < buf_linea(&p, inicio));
                    if !extra.is_empty() && antes && p.lsp.version() == version {
                        aplicar_en_buffer(p.doc.buf.upcast_ref(), &extra, c.utf8.get());
                    }
                });
            }
        }
    }

    fn buf_linea(p: &Pestana, offset: i32) -> i32 {
        p.doc.buf.iter_at_offset(offset).line()
    }
}

glib::wrapper! {
    pub struct Completar(ObjectSubclass<imp_completar::Completar>) @implements sourceview5::CompletionProvider;
}

// ── Hover ───────────────────────────────────────────────────────────────────

mod imp_ayuda {
    use super::*;
    use sourceview5::subclass::prelude::*;
    use std::future::Future;
    use std::pin::Pin;

    #[derive(Default)]
    pub struct Ayuda {
        pub(in crate::biacodigo) pestana: RefCell<Weak<Pestana>>,
        pub(in crate::biacodigo) ventana: RefCell<Weak<Ventana>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Ayuda {
        const NAME: &'static str = "LumenAyudaLsp";
        type Type = super::Ayuda;
        type Interfaces = (sourceview5::HoverProvider,);
    }

    impl ObjectImpl for Ayuda {}

    impl HoverProviderImpl for Ayuda {
        fn populate_future(&self, ctx: &sourceview5::HoverContext, display: &sourceview5::HoverDisplay) -> Pin<Box<dyn Future<Output = Result<(), glib::Error>> + 'static>> {
            let p = self.pestana.borrow().upgrade();
            let v = self.ventana.borrow().upgrade();
            let it = ctx.iter();
            let display = display.clone();
            Box::pin(async move {
                let nada = || glib::Error::new(gio::IOErrorEnum::NotFound, "nada");
                let (p, v, it) = (p.ok_or_else(nada)?, v.ok_or_else(nada)?, it.ok_or_else(nada)?);
                let mut partes: Vec<(String, bool)> = Vec::new();
                // Primero, el error de esa línea (si lo hay).
                if let Some(ruta) = p.doc.ruta() {
                    for d in v.diagnosticos_en(&ruta, it.line()) {
                        partes.push((glib::markup_escape_text(&d.mensaje).to_string(), true));
                    }
                }
                if let Some((c, uri)) = p.lsp.cliente() {
                    lsp_sincronizar(&p);
                    let pos = pos_de(&it, c.utf8.get());
                    if let Ok(r) = c.pedir_con_tope("textDocument/hover", json!({"textDocument": {"uri": uri}, "position": {"line": pos.linea, "character": pos.col}}), Duration::from_secs(4)).await
                        && !r.is_null()
                    {
                        let t = lsp::texto_hover(&r);
                        if !t.is_empty() {
                            partes.push((lsp::markdown_a_pango(&t), false));
                        }
                    }
                }
                if partes.is_empty() {
                    return Err(nada());
                }
                for (marcado, error) in partes {
                    let l = gtk::Label::new(None);
                    l.set_markup(&marcado);
                    l.set_xalign(0.0);
                    l.set_wrap(true);
                    l.set_wrap_mode(pango::WrapMode::WordChar);
                    l.set_max_width_chars(90);
                    l.set_selectable(true);
                    l.add_css_class(if error { "biacodigo-hover-error" } else { "biacodigo-hover" });
                    let rollo = gtk::ScrolledWindow::builder()
                        .hscrollbar_policy(gtk::PolicyType::Never)
                        .propagate_natural_height(true)
                        .propagate_natural_width(true)
                        .max_content_height(360)
                        .max_content_width(720)
                        .child(&l)
                        .build();
                    display.append(&rollo);
                }
                Ok(())
            })
        }
    }
}

glib::wrapper! {
    pub struct Ayuda(ObjectSubclass<imp_ayuda::Ayuda>) @implements sourceview5::HoverProvider;
}

// ── Montarlo en las pestañas ────────────────────────────────────────────────

impl Ventana {
    /// Pone el autocompletado y el hover en la vista de la pestaña (una vez).
    pub(super) fn instalar_completar(self: &Rc<Self>, p: &Rc<Pestana>) {
        if p.proveedores.borrow().is_some() {
            return;
        }
        let comp: Completar = glib::Object::new();
        *comp.imp().pestana.borrow_mut() = Rc::downgrade(p);
        let ayuda: Ayuda = glib::Object::new();
        *ayuda.imp().pestana.borrow_mut() = Rc::downgrade(p);
        *ayuda.imp().ventana.borrow_mut() = Rc::downgrade(self);
        let completion = p.doc.vista.completion();
        completion.add_provider(&comp);
        completion.set_show_icons(true);
        completion.set_select_on_show(true);
        let hover = p.doc.vista.hover();
        hover.add_provider(&ayuda);
        hover.set_hover_delay(450);
        *p.proveedores.borrow_mut() = Some((comp, ayuda));
    }

    pub(super) fn instalar_completar_todas(self: &Rc<Self>) {
        let lista = self.pestanas.borrow().clone();
        for p in lista.iter().filter(|p| p.lsp.cliente().is_some()) {
            self.instalar_completar(p);
        }
    }
}
