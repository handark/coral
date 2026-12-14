# 0003. Toolchain de build

- Estado: aceptado
- Fecha: 2026-12-13

## Contexto
Rust viene de Homebrew (sin rustup) y no hay Xcode completo, solo Command Line
Tools. libghostty-vt se compila con Zig desde `build.rs`.

## Decisión
- `script/cargo` envuelve a cargo y pone `zig@0.15` (keg-only de Homebrew)
  primero en `PATH`. El Zig por defecto de Homebrew (0.17) no compila el commit
  de Ghostty que fija `libghostty-vt-sys` 0.2.2.
- `.cargo/config.toml` fuerza `LIBGHOSTTY_VT_SYS_OPTIMIZE=ReleaseFast` y
  `LIBGHOSTTY_VT_SYS_CPU=apple_m1`. Sin esto, el perfil release (que lleva
  `debug = "line-tables-only"`) hace que Zig compile en Debug con su
  DebugAllocator y el benchmark tarda más de 10 minutos.
- `gpui_platform_apple` con la feature `runtime_shaders` evita necesitar
  `xcrun metal`.
- `rust-toolchain.toml` documenta la versión, aunque sin rustup no se aplica.
- CI en `macos-15` instala Zig 0.15.2 con `mlugg/setup-zig`.

## Consecuencias
- Quien clone el repo necesita `brew install zig@0.15` y usar `script/cargo`.
- Si pasamos a bindings propios contra la ABI 1.0 (ADR 0002) podremos subir de
  versión de Zig y quitar el wrapper.
- `apple_m1` deja fuera Macs Intel; aceptable porque el objetivo es Apple Silicon.
