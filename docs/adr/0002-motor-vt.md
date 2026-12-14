# 0002. Motor VT: libghostty-vt

- Estado: aceptado
- Fecha: 2026-12-13

## Contexto
El motor VT parsea la salida del PTY, mantiene la grilla y el scrollback, y nos
da lo que pintamos. Comparamos los dos candidatos maduros con el mismo arnés
(`spikes/spike_common/src/bench.rs`) detrás del mismo trait `VtBackend`.

## Método
- Grilla 200x50, scrollback de 100 000 líneas, entrada en trozos de 64 KB.
- 64 MB por carga, generados de forma determinista:
  - `plain`: texto ASCII.
  - `ansi16`: 16 colores ANSI + negrita, como cargo, npm o git diff.
  - `truecolor_stress`: SGR truecolor y 256 colores aleatorios; casi cada token
    tiene un estilo distinto. Caso extremo.
  - `unicode`: CJK, emoji, secuencias ZWJ.
  - `cursor`: movimientos de cursor y borrados, como un TUI.
- Snapshot: costo de copiar el viewport a nuestro `GridSnapshot`, 500 muestras.
- Memoria: `phys_footprint` (lo que muestra Monitor de Actividad) antes y después
  de llenar el scrollback, medido antes de generar las entradas grandes.
- 3 corridas por backend, Apple Silicon, build release. Se reporta la mediana.
  JSON crudo en `bench-results/`.

## Resultados (mediana de 3)

| Métrica | libghostty-vt | alacritty_terminal |
|---|---:|---:|
| plain (MB/s) | **689** | 140 |
| ansi16 (MB/s) | **258** | 103 |
| truecolor_stress (MB/s) | 78 | **141** |
| unicode (MB/s) | **272** | 119 |
| cursor (MB/s) | **200** | 117 |
| snapshot p50 / p99 (ms) | 0.354 / 0.459 | **0.171 / 0.241** |
| memoria con 100k líneas (MB) | **166** | 507 |

Lectura:
- libghostty gana entre 1,7x y 4,9x en throughput en las cargas reales y usa
  ~3x menos memoria con el mismo scrollback.
- Pierde en `truecolor_stress` (deduplicación de estilos por página cuando casi
  todo es único). Es un caso extremo; aun así 78 MB/s es mucho más de lo que
  produce cualquier programa real.
- Su snapshot cuesta el doble, pero 0,46 ms p99 es ~3 % del presupuesto de un
  frame a 60 Hz y lo hacemos en el hilo VT, no en el de UI.

## Trampa encontrada
`TerminalOptions::max_scrollback` del crate `libghostty-vt` 0.2.2 dice "líneas"
en su documentación, pero Ghostty lo interpreta como **bytes** (`PageList`
`max_size`). La primera medición guardó ~100 KB de scrollback y salió inflada.
El backend ahora convierte líneas a bytes y el benchmark reporta las filas
realmente guardadas (100 051 vs 100 000).

## Decisión
libghostty-vt como motor VT. alacritty_terminal queda como backend alternativo
detrás del trait `VtBackend` mientras dure la Fase 1, por si aparece un bloqueo.

## Consecuencias
- Los bindings Rust 0.2.2 son pre-1.0 y fijan un commit de Ghostty que exige
  Zig 0.15.2 (ver ADR 0003). La ABI C de libghostty-vt es estable desde la 1.0:
  en Fase 1 evaluamos generar nuestros propios bindings con bindgen contra la
  1.0 para no depender del crate.
- Ganamos gratis lo que Ghostty ya resuelve: Kitty keyboard, OSC 8, búsqueda,
  reflow, grafemas.
- Hay que vigilar el costo del snapshot cuando añadamos bloques y búsqueda;
  si sube, pasamos a snapshots incrementales con las filas sucias.
