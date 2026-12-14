# 0001. Framework de UI: GPUI

- Estado: aceptado (pendiente de la prueba visual interactiva)
- Fecha: 2026-12-13

## Contexto
La UI es la prioridad del proyecto: pestañas verticales, paneles, bloques tipo
Warp, editor de comandos tipo IDE, blur y opacidad nativos, y 120 Hz en
ProMotion. Queremos Rust en toda la base.

## Opciones
1. **GPUI 0.3 (Zed).** Rust, render en Metal, layout tipo flexbox, texto con
   CoreText, entrada IME, ventanas con blur. Lo usa Zed en producción. API
   pre-1.0 que cambia entre versiones; poca documentación fuera del código de Zed.
2. **Rust core + Swift/AppKit (modelo Ghostty).** La UI más nativa posible, pero
   dos lenguajes, un puente FFI y doble trabajo en cada pantalla.
3. **Tauri / webview.** Rápido de maquetar, pero la latencia y el renderizado de
   la grilla no alcanzan a una terminal nativa.
4. **egui / iced.** Rust puro, pero lejos de la calidad visual de macOS que pide
   el proyecto (texto, blur, accesibilidad).

## Evidencia de la Fase 0
- Los dos prototipos (`spikes/`) compilan con GPUI 0.3.0 y abren una ventana con
  barra de título transparente, semáforos en (16,16), barra lateral de pestañas
  verticales con los tokens Coral, blur con `CORAL_OPACITY < 1` y la grilla
  pintada con `canvas()` (fondos fusionados + runs de texto por estilo).
- Sin Xcode completo: la feature `runtime_shaders` de `gpui_platform_apple`
  compila los shaders Metal en tiempo de ejecución. Basta con Command Line Tools.
- La barra de estado mide fps, latencia tecla→frame (p50/p99) y tiempo de
  pintado p99. **Falta** recoger esos números a mano (ver Consecuencias).

## Decisión
GPUI como framework de UI. El plan B (opción 2) queda documentado en PLAN.md §2
por si GPUI bloquea algo crítico (IME, accesibilidad, blur).

## Consecuencias
- Fijamos `gpui = 0.3.0` exacto y actualizamos a propósito, no por arrastre.
- Toda la lógica vive en crates sin UI (`coral_*`), así un cambio de framework
  solo toca la capa de vista.
- Antes de cerrar la Fase 0 hay que completar la prueba interactiva: zsh, vim,
  htop, resize, scroll, IME (acentos y japonés), VoiceOver, y anotar fps y
  latencia. Si la latencia tecla→frame p99 supera 16 ms o el IME falla, se
  reabre esta decisión.
- `runtime_shaders` añade un pequeño costo al primer arranque; en release se
  puede volver a shaders precompilados si se instala Xcode en CI.
