//! Tooltip de la cápsula bajo el ratón. Lógica pura aquí; el control Win32 está en `host::Tooltip`.

/// Qué hacer con el tooltip tras un movimiento del ratón.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TipAction {
    None,
    Show { text: String, x: i32, y: i32 },
    /// Misma cápsula con el tooltip visible, pero el texto cambió (p. ej. "Leído hace N s").
    SetText(String),
    Hide,
}

/// Recuerda qué cápsula tiene el tooltip visible, para no reposicionarlo en cada movimiento.
#[derive(Default)]
pub struct TipTracker {
    shown: Option<(String, String)>, // (clave, texto)
}

impl TipTracker {
    /// `hit` = (clave de la cápsula, texto) bajo el ratón, o `None` si no hay ninguna.
    /// `cursor` en coordenadas de pantalla.
    pub fn update(&mut self, hit: Option<(&str, String)>, cursor: (i32, i32)) -> TipAction {
        match hit {
            Some((key, text)) => {
                match &self.shown {
                    Some((k, t)) if k == key => {
                        if *t == text {
                            TipAction::None
                        } else {
                            self.shown = Some((key.to_string(), text.clone()));
                            TipAction::SetText(text)
                        }
                    }
                    _ => {
                        self.shown = Some((key.to_string(), text.clone()));
                        TipAction::Show { text, x: cursor.0, y: cursor.1 }
                    }
                }
            }
            None => self.leave(),
        }
    }

    pub fn is_shown(&self) -> bool {
        self.shown.is_some()
    }

    /// El ratón salió de la ventana o se abrió un menú.
    pub fn leave(&mut self) -> TipAction {
        if self.shown.take().is_some() {
            TipAction::Hide
        } else {
            TipAction::None
        }
    }
}

/// Posición de la esquina superior izquierda del tooltip: centrado sobre el cursor, encima si el
/// cursor está en la mitad inferior del monitor (barra abajo) y debajo si no; siempre dentro del monitor.
/// `monitor` = (izq, arriba, der, abajo); `size` = (ancho, alto) del tooltip.
pub fn tip_position(cursor: (i32, i32), size: (i32, i32), monitor: (i32, i32, i32, i32)) -> (i32, i32) {
    const GAP: i32 = 16;
    let (ml, mt, mr, mb) = monitor;
    let (w, h) = size;
    let mut x = cursor.0 - w / 2;
    let lower_half = cursor.1 > (mt + mb) / 2;
    let mut y = if lower_half { cursor.1 - h - GAP } else { cursor.1 + GAP + 8 };
    x = x.min(mr - w).max(ml);
    y = y.min(mb - h).max(mt);
    (x, y)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn muestra_una_vez_por_capsula() {
        let mut t = TipTracker::default();
        assert_eq!(t.update(None, (0, 0)), TipAction::None);
        let a = t.update(Some(("a", "A\nx".into())), (10, 20));
        assert_eq!(a, TipAction::Show { text: "A\nx".into(), x: 10, y: 20 });
        assert_eq!(t.update(Some(("a", "A\nx".into())), (12, 20)), TipAction::None);
        assert_eq!(t.update(Some(("a", "A\ny".into())), (12, 20)), TipAction::SetText("A\ny".into()));
        assert!(matches!(t.update(Some(("b", "B".into())), (50, 20)), TipAction::Show { .. }));
        assert_eq!(t.update(None, (90, 20)), TipAction::Hide);
        assert_eq!(t.update(None, (91, 20)), TipAction::None);
        assert!(matches!(t.update(Some(("b", "B".into())), (50, 20)), TipAction::Show { .. }));
        assert_eq!(t.leave(), TipAction::Hide);
        assert_eq!(t.leave(), TipAction::None);
    }

    #[test]
    fn posicion() {
        let mon = (0, 0, 1920, 1080);
        // barra abajo: el tooltip va encima del cursor
        let (x, y) = tip_position((1000, 1060), (200, 60), mon);
        assert_eq!(x, 900);
        assert!(y + 60 < 1060);
        // barra arriba: debajo
        let (_, y) = tip_position((1000, 10), (200, 60), mon);
        assert!(y > 10);
        // se queda dentro del monitor
        assert_eq!(tip_position((5, 1060), (200, 60), mon).0, 0);
        assert_eq!(tip_position((1915, 1060), (200, 60), mon).0, 1720);
        // monitor secundario con origen negativo
        let (x, _) = tip_position((-1900, 1060), (200, 60), (-1920, 0, 0, 1080));
        assert!(x >= -1920);
    }
}
