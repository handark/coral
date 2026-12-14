# Plan: terminal propia para macOS (nombre en clave «Coral»)

> Estado: **borrador para aprobación**. No hay código todavía. «Coral» es un nombre provisional, inspirado en el acento salmón de *Creador de videos*; cámbialo cuando quieras.
>
> Fuentes estudiadas: el código local de `ghostty/` y `warp/`, la UI de `creador-videos/`, las páginas de documentación de Ghostty y Warp que enlazaste, y el estado actual de GPUI y libghostty-vt (diciembre de 2026).

---

## 0. Resumen ejecutivo

| Decisión | Propuesta |
|---|---|
| Lenguaje | **Rust**, sí. Es buena opción (ver §2), con dos condiciones: no escribir nuestro propio framework de UI ni nuestro propio emulador VT desde cero. |
| Emulación VT | **libghostty-vt** (C ABI estable 1.0 desde noviembre de 2026) vía FFI. Alternativa probada: `alacritty_terminal`. Se decide con un *spike* medido en la Fase 0. |
| UI y ventanas | **GPUI** (el framework de Zed, Rust, Metal nativo en macOS, ya separado de Zed como paquete propio). Alternativa: `warpui_core` (MIT). También se decide en la Fase 0. |
| Renderizado | Metal a través de GPUI; rejilla de celdas con atlas de glifos y Core Text para el modelado. Objetivo: 120 Hz en ProMotion. |
| Shell | zsh primero. Integración automática por `ZDOTDIR`, como Ghostty, con marcas **OSC 133** y un canal propio JSON para metadatos, como hace Warp. |
| IA | Claude API (Haiku para sugerencias rápidas, Sonnet para explicar errores). Primero historial y heurísticas locales, LLM solo cuando aporta; igual que el `next_command_model` de Warp. |
| Datos | SQLite (`rusqlite`) para historial enriquecido: comando, cwd, rama git, duración, código de salida, sesión. |
| Configuración | Fichero TOML con *hot reload* + ventana de ajustes nativa. Todo configurable, con valores por defecto con criterio (pestañas verticales). |
| Diseño | Sistema de diseño derivado de *Creador de videos* (tokens reales en §6) y criterios de calidad visual medibles. |

---

## 1. Qué tomamos de cada uno

| Área | De Ghostty | De Warp | Lo que añadimos |
|---|---|---|---|
| Núcleo VT | Su motor completo (libghostty-vt): conformidad xterm, Kitty keyboard/graphics, grafemas, búsqueda, snapshots | — | Bloques encima del grid, no en lugar del grid |
| Rendimiento | Hilos separados IO/render, Metal, atlas | — | Presupuestos de rendimiento en CI |
| Shell integration | Inyección automática, OSC 133 A/B/C/D, OSC 7 cwd, cursor por keymap, wrapper `sudo`, robustez con plugins (p10k, zinit) | Hooks `Preexec`/`Precmd`/`CommandFinished` con JSON (DCS hex) | Canal JSON con rama git, duración y entorno |
| Bloques | Selección de salida de comando, salto entre prompts | Bloques como unidad de UI: cabecera, copiar, compartir, filtrar | Bloques fijables, plegables y «solo errores» |
| Editor de entrada | Option+clic para mover cursor | Editor tipo IDE: clic, selección, multilínea, atajos de macOS, funciona en SSH | Resaltado con tree-sitter, corrección en línea |
| Autocompletado | — | Specs de ~400 comandos, fuzzy, alias, generadores (ramas git) | Generadores ejecutados fuera de banda en local |
| Historial | — | Ctrl+R con cwd, duración, exit code; filtros `h:` | Filtros por proyecto, rama y estado |
| IA | — | Next command (historial primero, LLM después), sugerencias de prompt | Detección de proyecto y «cómo arranco esto» |
| SSH | `+ssh`: terminfo remoto, `SendEnv`, caché por host | «Warpify»: lleva la integración a la sesión remota | Las dos cosas en un solo wrapper |
| Temas | Cientos de temas (iterm2-color-schemes), `dark:X,light:Y`, el tema es un fichero de config | Temas YAML, imagen de fondo, creador de temas, sincronía con el SO | El tema también pinta la UI (tokens), importa ambos formatos |
| Ventana | Quick Terminal, splits nativos, blur, Secure Keyboard Entry | Opacidad, blur, tamaño inicial en columnas | Pestañas verticales por defecto con estado del proceso |

---

## 2. ¿Rust? Evaluación honesta

**A favor**
- Los dos referentes lo validan: Warp es Rust de punta a punta (82 crates, `wgpu`, `objc2`, `vte`, `tokio`, `diesel`). Zed (GPUI) también.
- Rendimiento y control de memoria para scrollback grande, parsing y render a 120 Hz.
- Ecosistema excelente para lo que necesitamos: `tokio`, `rusqlite`, `tree-sitter`, `nucleo` (fuzzy), `portable-pty`, `objc2-*` para AppKit, `serde`/`toml`, `reqwest` + SSE para la IA.
- Pruebas de primera: `cargo nextest`, `insta`, `proptest`, `criterion`, `cargo-fuzz`.

**En contra (y cómo lo mitigamos)**
- **La UI nativa de macOS en Rust es lo más difícil.** Warp tardó años en construir WarpUI. Ghostty eligió lo contrario: núcleo en Zig y la app en Swift/AppKit, y por eso se siente tan nativo. Mitigación: usar GPUI (ya probado en producción por Zed) y puentes `objc2` puntuales para lo que GPUI no cubre: blur de ventana, menús, Quick Terminal, Secure Keyboard Entry, Services.
- **GPUI está en transición** (se acaba de separar de Zed, versiones 0.3.x y forks comunitarios). Mitigación: fijar versión, aislar GPUI detrás de nuestro crate `coral_ui` y validar en la Fase 0 que cubre texto, IME, accesibilidad y transparencia.
- **libghostty-vt es C/Zig.** Compilarlo pide Zig en la máquina de desarrollo. Mitigación: crate `-sys` con build script y binario precompilado en CI. El ABI es estable desde 1.0. Los bindings Rust de la comunidad (`libghostty-vt` 0.2) son pre-1.0, así que escribiremos los nuestros con `bindgen` o los adoptaremos fijando versión.
- Curva de aprendizaje: como vienes de TypeScript, *ownership* y *lifetimes* cuestan al principio. El patrón de entidades con *handles* (GPUI y WarpUI lo usan) evita la mayoría de peleas con el *borrow checker*.

**Comparativa de enfoques de UI**

| Enfoque | Sensación macOS | Coste | Riesgo | Veredicto |
|---|---|---|---|---|
| A. Framework propio en Rust (como Warp) | Media, depende de nosotros | Muy alto | Alto | No |
| B. Núcleo Rust + app Swift/AppKit (como Ghostty) | Máxima | Alto (dos lenguajes, puente C) | Medio | Buena, pero no es «en Rust» |
| C. **Rust + GPUI + puentes objc2** | Alta | Medio | Medio (madurez de GPUI) | **Recomendada** |
| D. Tauri/webview (como Creador de videos) | Media | Bajo | Rendimiento del grid y latencia | No para el terminal |

Si el *spike* de GPUI falla en algo crítico (IME, blur, accesibilidad), el plan B es la opción B: mantenemos todo el núcleo en Rust y hacemos la capa de ventanas en Swift, como Ghostty.

---

## 3. Stack concreto

| Capa | Elección | Alternativa |
|---|---|---|
| PTY | `portable-pty` o `rustix` directo (`openpty`, `posix_spawn`) | — |
| VT | libghostty-vt 1.x (FFI) | `alacritty_terminal` |
| UI | GPUI fijado + `coral_ui` (componentes propios) | `warpui_core` |
| macOS nativo | `objc2`, `objc2-app-kit`, `objc2-quartz-core` | — |
| Texto | Core Text (vía GPUI) + atlas de glifos propio para el grid | `swash` |
| Async | `tokio` (IO, red), hilos dedicados para PTY y render | — |
| Persistencia | `rusqlite` + migraciones | `diesel` (lo usa Warp) |
| Config | `serde` + `toml` + `notify` (hot reload) + JSON Schema generado | — |
| Parsing de comandos | `tree-sitter-bash` + parser de specs propio | — |
| Fuzzy | `nucleo` | `fuzzy-matcher` |
| IA | `reqwest` + SSE contra Claude API; trait `AiProvider` | Ollama local más adelante |
| Secretos | Llavero de macOS (`security-framework`) para la API key | — |
| Distribución | Firma + notarización, `.dmg`, actualizaciones con Sparkle | — |

---

## 4. Arquitectura

### 4.1 Workspace de crates

```
coral/
├─ crates/
│  ├─ coral_app          # binario: arranque, menús, ciclo de vida, wiring
│  ├─ coral_ui           # sistema de diseño: tokens, componentes, iconos (sobre GPUI)
│  ├─ coral_workspace    # ventanas, pestañas, árbol de paneles, restauración de sesión
│  ├─ coral_terminal     # sesión: PTY + VT + bloques; sin dependencias de UI
│  ├─ coral_vt           # trait Vt + backend libghostty (y alacritty para el spike)
│  ├─ libghostty_vt_sys  # FFI generado con bindgen + build script
│  ├─ coral_render       # vista del grid: atlas, celdas, cursor, selección, resaltados
│  ├─ coral_shell        # scripts de integración (zsh, luego bash/fish) + parser de OSC/JSON
│  ├─ coral_blocks       # modelo de bloques sobre marcas OSC 133
│  ├─ coral_editor       # editor de entrada: buffer, cursor, selección, multilínea, undo
│  ├─ coral_lang         # tree-sitter, resaltado, detección de errores de sintaxis
│  ├─ coral_complete     # motor de completado: specs, generadores, rutas, git, alias
│  ├─ coral_history      # SQLite: historial enriquecido, búsqueda Ctrl+R
│  ├─ coral_search       # ⌘F: búsqueda en scrollback y bloques
│  ├─ coral_ai           # proveedores, contexto, redacción de secretos, sugerencias
│  ├─ coral_project      # detección de proyecto (Node, Rust, Python, Go, Docker, Make…)
│  ├─ coral_ssh          # wrapper ssh: terminfo, env, inyección de integración remota
│  ├─ coral_config       # esquema, carga, validación, hot reload, keybindings
│  ├─ coral_theme        # temas: formato propio + importadores Ghostty/Warp
│  └─ coral_testkit      # harness de PTY, render headless, fixtures, golden files
├─ assets/  (temas, specs de completado, scripts de shell, fuentes de iconos)
├─ docs/adr/            # decisiones de arquitectura
└─ xtask/               # tareas: bundle, firmar, benchmarks, golden update
```

Regla clave: **`coral_terminal`, `coral_blocks`, `coral_editor`, `coral_complete`, `coral_history`, `coral_ai` no dependen de la UI.** Así se prueban sin ventana y podríamos tener una versión TUI o headless, como hace Warp con `warp_tui`.

### 4.2 Hilos y flujo de datos (por panel)

```
 teclado/ratón ─► UI (hilo principal, GPUI)
                    │  acción
                    ▼
            ┌── TerminalSession ──┐
 PTY  ◄─────┤ escritor             │
 PTY  ─────►│ hilo IO: lee bytes ─► libghostty-vt (estado) ─► eventos: OSC 133/7/JSON
            └──────────┬───────────┘                              │
                       │ snapshot del estado visible (render state)│
                       ▼                                           ▼
              hilo de render (Metal)                 BlockModel / History / AI
```

- Como Ghostty: IO y render en hilos separados; la UI nunca bloquea leyendo del PTY.
- El estado visible se pasa con un *render state* sucio/limpio (libghostty-vt lo expone) para redibujar solo filas cambiadas.
- Los eventos de integración (inicio de prompt, comando, fin con exit code, cwd) alimentan el modelo de bloques y el historial.

### 4.3 Cómo conviven bloques y grid

Warp reescribe el terminal alrededor de bloques; Ghostty mantiene un grid clásico con marcas semánticas. Nosotros: **grid de Ghostty + capa de bloques encima**. Cada bloque es un rango de filas marcado por OSC 133 (A prompt, B entrada, C salida, D fin + exit code). La UI dibuja cabeceras, separadores, estado y acciones sobre ese rango. Ventajas: compatibilidad total con programas de pantalla completa (vim, htop) y con cualquier cosa que no tenga integración; los bloques son una mejora, no un requisito.

---

## 5. Funcionalidades, una a una

### 5.1 Ventanas, pestañas y paneles
- **Pestañas verticales por defecto** en una barra lateral (ancho redimensionable, plegable con ⌘\\). Cada pestaña muestra: título, cwd abreviado, rama git, proceso activo, punto de estado (corriendo / OK / error) y duración si lleva más de 10 s.
- Grupos de pestañas con color, arrastrar y soltar, renombrar con doble clic.
- Opción `tabs.position = "left" | "right" | "top" | "hidden"`.
- Paneles: árbol binario de splits (como `SplitTree.swift` de Ghostty). ⌘D vertical, ⌘⇧D horizontal, ⌘⌥flechas para moverse, zoom de panel, igualar tamaños, redimensionar con teclado.
- Nuevas pestañas y paneles heredan el cwd (vía OSC 7).
- Restauración de sesión: ventanas, pestañas, splits, cwd y scrollback (con los snapshots de libghostty-vt).
- Paleta de comandos ⌘⇧P con todas las acciones y sus atajos.
- Más adelante: Quick Terminal (ventana desplegable con atajo global), como Ghostty.

### 5.2 Integración con zsh
- **Inyección automática**: arrancamos zsh con `ZDOTDIR` apuntando a nuestro directorio, que carga el `.zshenv` del usuario y luego el nuestro, como Ghostty. Sin tocar los dotfiles del usuario. Opción de *source* manual documentada.
- Marcas **OSC 133** A/B/C/D (con exit code) y **OSC 7** para cwd. Reutilizamos las lecciones del script de Ghostty: nuestro `precmd` va el último, se reinstala si un plugin regenera `PS1`, y usa `133;P` para no romper p10k, zinit u oh-my-posh.
- Canal propio `OSC 7777;<json-hex>` (inspirado en el DCS JSON de Warp) para: duración precisa, rama git, `$VIRTUAL_ENV`, versión de node, usuario y host, lista de alias y funciones (para el resaltado de errores).
- Funciones opcionales: cursor de barra en el prompt, títulos automáticos, wrapper de `sudo` que preserva terminfo, sin confirmación al cerrar si estamos en el prompt.
- Compatibilidad probada con: zsh del sistema y de Homebrew, oh-my-zsh, powerlevel10k, starship, zinit, zsh-autosuggestions y zsh-syntax-highlighting (y desactivar los nuestros si detectamos los suyos, o al revés).
- Después: bash y fish con el mismo protocolo.

### 5.3 Bloques
- Cabecera con comando, cwd, hora, duración y exit code; borde lateral con el color del estado.
- Acciones: copiar comando, copiar salida, copiar ambos, volver a ejecutar, plegar, fijar arriba, explicar error con IA.
- Navegación ⌘↑/⌘↓ entre bloques; selección de bloque con clic.
- Filtro de bloque (buscar/grep dentro de la salida de un solo comando).

### 5.4 Búsqueda ⌘F en el scrollback
- Barra flotante arriba a la derecha del panel; resalta todas las coincidencias, contador «3 de 47», Enter / ⇧Enter para siguiente / anterior.
- Opciones: mayúsculas, palabra completa, regex.
- **Ámbitos**: todo el scrollback, solo el bloque actual o solo bloques con error. Así encuentras el error que quedó diez pantallas arriba durante un build.
- Atajo «ir al último error» (⌘⇧E): salta a la primera línea que coincide con patrones típicos (`error`, `ERR!`, `failed`, `panicked`, trazas) del último bloque fallido.
- Base técnica: la búsqueda de libghostty-vt (hilo propio, ventana deslizante sobre páginas) para no bloquear la UI con scrollbacks de millones de líneas.

### 5.5 Editor de comandos (tipo IDE)
- Cuando la integración indica «estamos en el prompt» (133;B), mostramos **nuestro editor** en lugar de escribir tecla a tecla en zle. Al pulsar Enter enviamos el buffer completo al PTY. Así lo hace Warp.
- Clic para colocar el cursor, arrastre y doble/triple clic para seleccionar, multilínea (⇧Enter), deshacer y rehacer, autocierre de comillas y paréntesis, atajos estándar de macOS (⌥←/→ por palabra, ⌘←/→ inicio y fin, ⌘A, etc.) y los de Emacs que espera un usuario de shell (Ctrl+A/E/K/U/W).
- Modo vim opcional (más adelante).
- Si no hay integración (un shell remoto sin preparar, un REPL), caemos al modo clásico con Option+clic para mover el cursor (truco de Ghostty: enviar flechas).
- **Funciona en SSH** porque el wrapper SSH lleva la integración al shell remoto (ver §5.10).

### 5.6 Resaltado y errores de sintaxis
- Resaltado en vivo de comando, subcomando, flags, argumentos, variables, cadenas y redirecciones con `tree-sitter-bash` + specs de comandos.
- Subrayado rojo discontinuo si el comando no existe (no está en `PATH`, alias, funciones ni builtins), comillas sin cerrar o estructuras incompletas.
- La lista de comandos válidos se refresca cuando cambia `PATH` o tras `source`, sin pedir abrir una sesión nueva (esto lo mejoramos respecto a Warp).

### 5.7 Autocompletado con Tab
- Menú flotante con fuzzy matching, descripción de cada opción e icono por tipo (comando, flag, ruta, rama, script).
- Fuentes: specs de comandos (formato JSON compatible con las specs abiertas de Fig y con las `command-signatures` de Warp), rutas del sistema de ficheros, **ramas y tags de git**, scripts de `package.json`, targets de `Makefile`, servicios de `docker compose`, hosts de `~/.ssh/config`.
- Generadores: en local los ejecuta nuestro proceso directamente en el cwd (más simple y rápido que los generadores *in-band* de Warp); en SSH se ejecutan en banda por el canal de integración.
- Expansión de alias (`gco` → `git checkout`) antes de completar.
- Configurable: Tab abre menú o acepta la autosugerencia; abrir el menú mientras escribes sí/no.

### 5.8 Autosugerencias
- Texto fantasma al final del cursor, como zsh-autosuggestions y Warp.
- Orden de fuentes (como `next_command_model.rs` de Warp): 1) mismo prefijo ejecutado en el mismo directorio, 2) historial global, 3) completado, 4) LLM solo si no hay nada.
- → o Ctrl+F acepta todo; ⌥→ acepta una palabra.
- Nunca sugerimos un comando cuyo último resultado fue un fallo, salvo que no haya otro.

### 5.9 Historial con Ctrl+R
- Panel con búsqueda fuzzy; cada fila muestra comando resaltado, directorio, rama, hace cuánto, duración y exit code (✓/✗).
- Filtros: `cwd:`, `repo:`, `branch:`, `ok:` / `fail:`, `>10s`; y pestañas «Este directorio / Este proyecto / Todo».
- ↑ en el editor: historial con búsqueda por prefijo.
- Cada panel tiene su historial mientras está abierto; se fusiona al cerrar (como Warp).
- Si el usuario tiene atuin o fzf en Ctrl+R, se lo dejamos al shell (configurable).
- Importación inicial de `~/.zsh_history`.

### 5.10 SSH
- Comando `coral ssh` (y alias opcional `ssh`) que combina lo mejor de los dos:
  - De Ghostty: instala nuestro terminfo en el remoto (`tic`), con caché por `usuario@host`, *fallback* a `xterm-256color`, `SendEnv COLORTERM TERM_PROGRAM`.
  - De Warp: inyecta la integración zsh/bash en la sesión remota, así tenemos bloques, editor IDE, exit codes y completado remoto.
- Sin dejar nada instalado en el remoto salvo el terminfo (opcional).
- Indicador visual de sesión remota en la pestaña y en el prompt (host en color).
- Hosts de `~/.ssh/config` en la paleta y el completado.

### 5.11 Sugerencias con IA
Lo que hace Warp, y lo que aplicamos:
1. **Siguiente comando**: tras terminar un bloque, buscamos en el historial casos parecidos (mismo comando, cwd y exit code) y qué se ejecutó después. Si hay una predicción con alta confianza, la usamos sin llamar al LLM. Si no, enviamos contexto compacto (últimos comandos, salida resumida, proyecto) a Haiku.
2. **Detección de proyecto** (`coral_project`): al entrar en un directorio leemos `package.json` (scripts y gestor por el lockfile: npm, pnpm, yarn, bun), `angular.json`, `next.config.*`, `Cargo.toml`, `pyproject.toml`, `go.mod`, `Makefile`, `docker-compose.yml`, `.nvmrc`, `.tool-versions`, `README`. Mostramos una tarjeta discreta «Proyecto Next.js · pnpm» con acciones: *instalar dependencias*, *arrancar en dev*, *tests*, *build*. Las sugerencias deterministas no gastan IA; la IA solo entra cuando el proyecto es ambiguo («¿cómo arranco esto?»).
3. **Lenguaje natural → comando**: escribir `# busca los ficheros .log de más de 100 MB` y obtener el comando listo para revisar (nunca se ejecuta solo).
4. **Explicar y corregir errores**: botón en un bloque fallido: explica el error y propone el comando corregido.
5. **Moverse**: `# ve al repo de enviared` usa el historial de cwd (frecuencia y recencia, tipo zoxide) antes que la IA.

Privacidad y control: IA desactivada hasta que pongas tu API key (guardada en el llavero), redacción de secretos antes de enviar (tokens, claves, `.env`), vista previa de lo que se envía, lista de directorios excluidos, y límite de gasto mensual.

### 5.12 Temas y personalización
- Formato de tema TOML propio que define **colores del terminal y tokens de la UI** (fondo de barra lateral, tarjetas, bordes, acento…). El tema por defecto «Coral Dark» sale de *Creador de videos* (§6).
- Importadores: temas de Ghostty (mismo formato clave=valor; incluye los cientos de iterm2-color-schemes) y temas YAML de Warp. Si un tema solo define colores ANSI, derivamos los tokens de UI automáticamente.
- `theme = { dark = "Coral Dark", light = "Coral Light" }` con cambio automático según el sistema.
- Selector de temas con **vista previa en vivo** sobre tu terminal real; ✓ para guardar, Esc para volver.
- Fuente, tamaño, peso, interlineado, ligaduras (por característica OpenType), trazos finos, contraste mínimo forzado (accesibilidad).
- Cursor: bloque, barra o subrayado; parpadeo; color.
- Ventana: opacidad, **blur** (API de macOS como hace Ghostty), imagen de fondo con opacidad, padding, tamaño inicial en columnas×filas, estilo de barra de título (nativa, transparente, oculta).

### 5.13 Configuración
- `~/.config/coral/config.toml`, con esquema JSON publicado (autocompletado en VS Code) y validación con errores claros dentro de la app.
- *Hot reload* al guardar.
- Ventana de ajustes nativa que escribe el mismo fichero (una sola fuente de verdad).
- Keybindings remapeables, incluidos atajos globales.

---

## 6. Sistema de diseño (tema principal)

### 6.1 Tokens extraídos de *Creador de videos*
Extraídos de `creador-videos/ui/style.css`:

| Token | Valor | Uso en Coral |
|---|---|---|
| `bg.base` | `#16171b` | Fondo de ventana y del terminal |
| `bg.surface` | `#232429` | Tarjetas, barra lateral, menús, bloques seleccionados |
| `bg.raised` | `#303138` | Inputs, selects, hover de pestañas |
| `border.subtle` | `#38393f` | Bordes de 1 px, separadores |
| `text.primary` | `#f4f4f6` | Texto principal |
| `text.body` | `#d1d2d7` | Párrafos, salida secundaria |
| `text.muted` | `#b8b9c2` | Etiquetas, cwd, metadatos |
| `accent` | `#ff9985` | Acento salmón: pestaña activa, cursor, botones primarios |
| `accent.fg` | `#ffb19e` | Texto e icono sobre selección con acento |
| `accent.bg` | `#372826` | Fondo de la pestaña o tarjeta seleccionada |
| `on.accent` | `#291614` | Texto sobre botón salmón |
| `success` | `#409b83` | Toggle activo, exit code 0 |
| `success.bright` | `#79ddbc` | Medidores, indicador de proceso corriendo |
| `warning` | `#f3ca78` | Estado en pausa, avisos |
| `focus` | `#9ac8ff` | Anillo de foco de 2 px con 2 px de separación |
| `track` | `#414249` / `#53545d` | Pistas de medidores y toggles apagados |

Falta un rojo de error en la app original. Propuesta: `danger #ff6b6b` (a validar contraste ≥ 4.5:1 sobre `#16171b`).

**Radios**: 10 px tarjetas y pestañas, 7 px controles, 12 px toggles, 6 px barras, 4 px iconos.
**Espaciado** (escala real usada): 6 · 9 · 12 · 14 · 20 · 30 px. Filas de lista de 48 px (44 px en modo compacto).
**Tipografía**: SF Pro (sistema). Base 14 px; título 25 px con tracking −0,8; sección 15 px peso 600; etiquetas 12–13 px; botones 15 px peso 650. Monoespaciada: SF Mono por defecto en el terminal y en datos (temporizadores, duraciones).
**Iconos**: trazo de 2 px, esquinas de 4 px, `currentColor`, como los de los modos Pantalla/Ventana/Área.
**Estados**: hover con `brightness(1.1)`, deshabilitado con opacidad 0,65, seleccionado con `accent.bg` + borde `accent` + texto `accent.fg`.

### 6.2 Componentes de `coral_ui`
Botón (primario salmón, secundario de superficie), toggle verde-teal, select, campo de texto, tarjeta, fila de lista, pestaña vertical, barra de búsqueda, menú de completado, paleta de comandos, tooltip, toast, insignia de exit code, cabecera de bloque, chip (rama git, proyecto, host), divisor de split, barra lateral, ventana de ajustes. Cada uno con estados: normal, hover, pulsado, foco, seleccionado, deshabilitado, cargando.

### 6.3 Criterios de calidad visual (checklist por PR de UI)
1. Solo tokens: cero colores o tamaños escritos a mano fuera de `coral_ui` (lo comprueba un lint).
2. Alineación a la escala de espaciado; bordes de 1 px nítidos en pantallas Retina (px enteros en el espacio del dispositivo).
3. Contraste WCAG AA: 4.5:1 texto normal, 3:1 iconos y bordes de controles; verificado con test automático por tema.
4. Foco visible con teclado en todo; toda acción alcanzable sin ratón.
5. Animaciones de 120–180 ms con *ease-out*, nunca bloquean la entrada; respetan «Reducir movimiento».
6. Sin saltos de layout al abrir menús, búsqueda o completado (posiciones estables).
7. Texto sin cortes: elipsis en cwd y títulos, tooltip con el valor completo.
8. Densidad: modo cómodo y compacto.
9. Captura de referencia (*golden*) actualizada y revisada en el PR.
10. Revisión con `design:design-critique` antes de cerrar cada pantalla nueva.

### 6.4 Pantallas a diseñar antes de programar (Fase 0)
Ventana principal con pestañas verticales y dos paneles · bloque OK y bloque con error · editor con autosugerencia y menú de completado · búsqueda ⌘F · Ctrl+R · tarjeta de proyecto con IA · selector de temas · ajustes · estado vacío de una pestaña nueva. Se hacen como prototipo HTML con los tokens reales (rápido de iterar) y se aprueban contigo antes de la Fase 1.

---

## 7. Fases e hitos

Tallas relativas: S ≈ 1 semana, M ≈ 2–3, L ≈ 4–6, para una persona a tiempo completo con ayuda de Claude.

| Fase | Contenido | Talla | Criterio de salida |
|---|---|---|---|
| **0. Fundaciones y spikes** | Workspace, CI (fmt, clippy, nextest), ADRs. Spike A: ventana GPUI con libghostty-vt ejecutando zsh. Spike B: mismo con `alacritty_terminal`. Pruebas de IME, blur, accesibilidad. Tokens + prototipos de pantallas | M | ADRs firmados de UI y VT con números (latencia, FPS, memoria). Pantallas aprobadas por ti |
| **1. Terminal núcleo** | PTY, VT, render Metal, fuentes y ligaduras, selección y copia, scrollback, ⌘F básico, config TOML con hot reload, tema Coral Dark | L | Lo usas a diario para trabajo normal: vim, htop, `npm run dev` sin fallos. Pasa vttest básico |
| **2. Espacio de trabajo** | Ventanas, pestañas verticales, splits, paleta de comandos, keybindings, restauración de sesión | M | Flujo completo sin ratón; sesión restaurada tras reiniciar |
| **3. Integración zsh y bloques** | Inyección, OSC 133/7, canal JSON, bloques en la UI, navegación entre bloques, historial SQLite, ⌘F por ámbitos e «ir al último error» | M | Funciona con oh-my-zsh, p10k y starship; exit code y duración correctos en el 100 % de la batería de tests |
| **4. Editor y autosugerencias** | Editor IDE, multilínea, resaltado tree-sitter, subrayado de errores, autosugerencias, Ctrl+R | L | Latencia de tecla en editor < 8 ms p99; tareas de prueba de usuario superadas |
| **5. Completado** | Motor de specs, rutas, git, scripts, alias, menú | M | Top 50 comandos que usas, cubiertos; menú en < 50 ms |
| **6. IA** | Proveedor Claude, detección de proyecto, siguiente comando, lenguaje natural, explicar error, privacidad | M | Evals: ≥ 80 % de acierto en «arrancar proyecto» sobre 30 repos; redacción de secretos con 0 fugas en la batería |
| **7. SSH** | Wrapper, terminfo, inyección remota, editor y bloques en remoto | M | Bloques y editor funcionan en un servidor Linux real |
| **8. Temas y personalización** | Selector con vista previa, Coral Light, importadores Ghostty/Warp, opacidad, blur, imagen de fondo, ajustes nativos | M | 20 temas importados verificados con contraste; cambio de tema en < 100 ms |
| **9. Pulido y distribución** | Accesibilidad (VoiceOver), rendimiento, Quick Terminal, firma, notarización, Sparkle, beta | M | Checklist de calidad visual al 100 %; beta con 5 personas |

El orden prioriza tener algo usable cuanto antes (Fase 1) porque probar la terminal a diario es la mejor fuente de errores. La IA va en la 6 porque depende de bloques, historial y editor, aunque `coral_project` (detección determinista) se puede adelantar a la Fase 3.

---

## 8. Estrategia de pruebas

### 8.1 Pruebas de código
| Tipo | Herramienta | Qué cubre |
|---|---|---|
| Unitarias | `cargo nextest` | Editor (buffer, selección, undo), completado, parser de specs, historial, config, temas, detección de proyecto |
| Propiedades | `proptest` | Editor: cualquier secuencia de ediciones deja un estado válido; round-trip de config y temas |
| Fuzzing | `cargo-fuzz` | Parser de OSC y del canal JSON, importadores de temas (entrada no confiable) |
| Integración PTY | `coral_testkit` (PTY real + zsh real) | Arranca zsh con nuestra integración y comprueba eventos: prompt, comando, exit code, cwd. Matriz: zsh del sistema/Homebrew × oh-my-zsh, p10k, starship, zinit |
| Conformidad VT | vttest / esctest | Regresiones al actualizar libghostty-vt |
| Snapshot de estado | `insta` | Modelo de bloques, resultados de completado, menús |
| Visual | Render headless a textura → PNG, comparación con tolerancia (`dssim`) | Cada componente y pantalla × tema oscuro/claro × 1x/2x. Golden files revisados en el PR |
| E2E | Driver interno por socket local (acciones + captura de frame), como el framework `integration` de Warp | Flujos: abrir split, buscar, Ctrl+R, aceptar sugerencia |
| Rendimiento | `criterion` + benchmarks propios en CI | Throughput (`cat` de 1 GB, vtebench), latencia de tecla, tiempo de frame, memoria con 1M líneas, arranque en frío |
| Evals de IA | Dataset propio de repos y sesiones | Acierto, latencia, coste por sugerencia; se ejecutan antes de cambiar prompts o modelos |
| Seguridad | `cargo audit`, `cargo deny`, revisión de redacción de secretos | Dependencias, fugas a la API |

**Presupuestos de rendimiento** (fallan el CI si se superan en > 10 %): arranque < 150 ms a primer frame; latencia tecla→pantalla < 10 ms p99; 120 FPS sostenidos con salida intensa; memoria < 150 MB con 100k líneas; búsqueda ⌘F < 100 ms en 1M líneas.

### 8.2 Pruebas de usuario
- **Dogfooding diario** desde la Fase 1, con un comando «Enviar feedback» que adjunta versión y log (sin contenido del terminal).
- **Sesiones con tareas** al final de las fases 3, 4, 6 y 8, con 5 desarrolladores: encontrar un error en la salida de un build largo, recuperar un comando de hace días con Ctrl+R, arrancar un proyecto desconocido, dividir y reorganizar paneles, cambiar de tema y fuente. Medimos éxito, tiempo y errores; cuestionario SUS al final.
- Prueba de **primer arranque** (onboarding) con alguien que nunca la vio.
- Revisión de **accesibilidad** con VoiceOver y Aumentar contraste.
- Telemetría solo local y opcional (tiempos de arranque, crashes), nunca comandos ni salida.

---

## 9. Skills de Claude por fase

| Fase | Skills recomendadas | Para qué |
|---|---|---|
| 0 | `engineering:architecture`, `engineering:system-design` | ADRs de UI, VT, hilos y persistencia |
| 0 | `design:design-system`, `frontend-design:frontend-design` | Formalizar tokens y prototipar pantallas en HTML con calidad |
| 0 | `engineering:testing-strategy` | Concretar la matriz de pruebas y el harness |
| 0 | `skill-creator`, `find-skills` | Crear skills propias del proyecto (abajo) y buscar skills de Rust de la comunidad |
| 1–9 | `code-review`, `simplify` | Revisión de cada cambio antes de integrarlo |
| 1–9 | `engineering:debug` | Errores de render, PTY y concurrencia |
| 2, 4, 8 | `design:design-critique`, `design:ux-copy` | Revisar cada pantalla y los textos de la UI |
| 4, 8, 9 | `design:accessibility-review` | WCAG AA, foco, VoiceOver |
| 6 | `claude-api` | Modelos, streaming, caché de prompts, tool use y costes |
| 6, 7 | `security-review` | Redacción de secretos, wrapper SSH, temas no confiables |
| 3, 6, 8 | `design:user-research`, `design:research-synthesis` | Guiones de pruebas de usuario y síntesis de resultados |
| 9 | `engineering:documentation`, `engineering:deploy-checklist` | Docs de usuario, firma, notarización y release |
| continuo | `engineering:tech-debt` | Revisión al cerrar cada fase |
| verificación | `run`, `computer-use` | Lanzar la app y comprobar visualmente el cambio real |

**Skills propias a crear** (como hace Warp con `gui-ui-guidelines` o `gui-integration-test`):
- `coral-ui-guidelines`: tokens, componentes y la checklist de §6.3.
- `coral-verify-change`: compilar, lanzar, capturar y comparar con golden files.
- `coral-shell-integration-test`: ejecutar la matriz de zsh y plugins.
- `coral-perf-check`: ejecutar benchmarks y comparar con los presupuestos.

---

## 10. Riesgos y mitigaciones

| Riesgo | Impacto | Mitigación |
|---|---|---|
| GPUI inmaduro o con API cambiante | Alto | Fijar versión, capa `coral_ui`, spike en Fase 0, plan B Swift |
| IME y accesibilidad en GPUI | Alto | Probarlo en el spike con japonés y VoiceOver; si falla, puente AppKit para el campo de entrada |
| Editor propio vs. zle (plugins que esperan zle) | Medio | Modo clásico por pestaña o directorio; detectar plugins incompatibles |
| Integración rota por plugins de prompt | Medio | Aprender del script de Ghostty; matriz de tests con p10k, starship, zinit |
| Compilar libghostty-vt (Zig) | Bajo | Binario precompilado en CI; `alacritty_terminal` como alternativa |
| Coste o latencia de la IA | Medio | Historial y heurísticas primero, Haiku, caché de prompts, límite mensual |
| Alcance enorme | Alto | Fases con criterio de salida; no empezar la siguiente sin usar la anterior a diario |

---

## 11. Lo que necesito que apruebes

1. **Stack**: Rust + GPUI + libghostty-vt, decidido definitivamente tras los spikes de la Fase 0 (con plan B Swift si GPUI falla).
2. **Orden de fases** (§7): núcleo usable primero, IA en la Fase 6 con la detección de proyecto adelantada.
3. **Tema principal** con los tokens de §6.1 y el rojo de error propuesto.
4. **Nombre en clave** «Coral» (o el que prefieras).
5. **Proveedor de IA**: Claude API con tu propia API key.

Con tu aprobación empiezo por la Fase 0: inicializo el repo, escribo los ADRs, los dos spikes y los prototipos de pantalla para que los revises.
