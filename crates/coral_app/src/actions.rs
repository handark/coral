//! App actions and their default shortcuts.

use gpui::{App, KeyBinding, Menu, MenuItem, OsAction, actions};

actions!(
    coral,
    [
        Quit,
        Hide,
        HideOthers,
        ShowAll,
        Minimize,
        ToggleFullScreen,
        OpenConfig,
        Copy,
        Paste,
        SelectAll,
        Find,
        FindNext,
        FindPrevious,
        ScrollToTop,
        ScrollToBottom,
        ScrollPageUp,
        ScrollPageDown,
        IncreaseFontSize,
        DecreaseFontSize,
        ResetFontSize,
    ]
);

pub fn bind_keys(cx: &mut App) {
    let t = Some("Terminal");
    cx.bind_keys([
        KeyBinding::new("cmd-q", Quit, None),
        KeyBinding::new("cmd-h", Hide, None),
        KeyBinding::new("alt-cmd-h", HideOthers, None),
        KeyBinding::new("cmd-m", Minimize, None),
        KeyBinding::new("ctrl-cmd-f", ToggleFullScreen, None),
        KeyBinding::new("cmd-,", OpenConfig, None),
        KeyBinding::new("cmd-c", Copy, t),
        KeyBinding::new("cmd-v", Paste, t),
        KeyBinding::new("cmd-a", SelectAll, t),
        KeyBinding::new("cmd-f", Find, t),
        KeyBinding::new("cmd-g", FindNext, t),
        KeyBinding::new("shift-cmd-g", FindPrevious, t),
        KeyBinding::new("cmd-up", ScrollToTop, t),
        KeyBinding::new("cmd-home", ScrollToTop, t),
        KeyBinding::new("cmd-down", ScrollToBottom, t),
        KeyBinding::new("cmd-end", ScrollToBottom, t),
        KeyBinding::new("shift-pageup", ScrollPageUp, t),
        KeyBinding::new("shift-pagedown", ScrollPageDown, t),
        KeyBinding::new("cmd-pageup", ScrollPageUp, t),
        KeyBinding::new("cmd-pagedown", ScrollPageDown, t),
        KeyBinding::new("cmd-=", IncreaseFontSize, t),
        KeyBinding::new("cmd-+", IncreaseFontSize, t),
        KeyBinding::new("cmd--", DecreaseFontSize, t),
        KeyBinding::new("cmd-0", ResetFontSize, t),
    ]);
}

pub fn menus() -> Vec<Menu> {
    vec![
        Menu::new("Coral").items([
            MenuItem::action("Ajustes…", OpenConfig),
            MenuItem::separator(),
            MenuItem::action("Ocultar Coral", Hide),
            MenuItem::action("Ocultar otros", HideOthers),
            MenuItem::action("Mostrar todo", ShowAll),
            MenuItem::separator(),
            MenuItem::action("Salir de Coral", Quit),
        ]),
        Menu::new("Edición").items([
            MenuItem::os_action("Copiar", Copy, OsAction::Copy),
            MenuItem::os_action("Pegar", Paste, OsAction::Paste),
            MenuItem::os_action("Seleccionar todo", SelectAll, OsAction::SelectAll),
            MenuItem::separator(),
            MenuItem::action("Buscar…", Find),
            MenuItem::action("Buscar siguiente", FindNext),
            MenuItem::action("Buscar anterior", FindPrevious),
        ]),
        Menu::new("Visualización").items([
            MenuItem::action("Aumentar texto", IncreaseFontSize),
            MenuItem::action("Reducir texto", DecreaseFontSize),
            MenuItem::action("Tamaño real", ResetFontSize),
            MenuItem::separator(),
            MenuItem::action("Ir al principio", ScrollToTop),
            MenuItem::action("Ir al final", ScrollToBottom),
            MenuItem::separator(),
            MenuItem::action("Pantalla completa", ToggleFullScreen),
        ]),
        Menu::new("Ventana").items([MenuItem::action("Minimizar", Minimize)]),
    ]
}
