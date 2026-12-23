# Coral

La terminal de tu Mac, repensada. Coral junta lo mejor de Warp (bloques de
comandos, un editor de verdad en el prompt, IA cuando la pides) y de Ghostty
(velocidad, aspecto nativo, integración con la shell). Está escrita en Rust
sobre GPUI y usa libghostty-vt para entender lo que imprimen los programas.

- **Bloques:** cada comando y su salida son una unidad que puedes copiar,
  recorrer y explicar.
- **Editor en el prompt:** colores, Tab, sugerencias de tu historial y Ctrl+R.
- **Comandos favoritos:** guarda con un nombre los que repites (⌘⌥F) y
  ejecútalos desde su lista (⌘⇧F), en su carpeta y en otra pestaña si quieres.
- **IA opcional y de tu elección:** Claude, OpenAI, Gemini, cualquier
  servicio compatible con OpenAI, u Ollama en tu Mac sin que nada salga del
  equipo. Escribe `# lo que quieres hacer` o pulsa «Explicar» en un error.
- **SSH con bloques y editor**, sin instalar nada en el servidor.
- **Más de 800 temas** (los de Ghostty y Warp que tengas), con vista previa.
- **Accesible:** VoiceOver y «Aumentar contraste».
- **En español e inglés:** sigue el idioma de tu Mac o el que elijas en Ajustes.

## Descargar

La última versión está en
[Releases](https://github.com/handark/coral/releases). Abre el `.dmg` y
arrastra Coral a Aplicaciones. Necesita macOS 13 o posterior y un Mac con
Apple silicon.

Mientras la app no esté notarizada por Apple, macOS la bloquea la primera
vez. Ábrela así: clic derecho sobre Coral → **Abrir**, o en Ajustes del
Sistema → Privacidad y seguridad → **Abrir igualmente**.

## Configuración

`⌘,` abre los Ajustes: apariencia, editor e IA. Todo se guarda en
`~/.config/coral/config.toml`, con cada opción comentada, que también se puede
editar a mano. Los cambios se aplican al momento.

## Compilar

Requisitos: macOS, Rust estable y `zig@0.15` de Homebrew (no hace falta Xcode).

```bash
brew install zig@0.15
script/cargo build --release
script/bundle          # Coral.app y el .dmg en target/release/
```

`script/cargo` es `cargo` con el Zig correcto en el PATH. Las decisiones de
arquitectura están en [docs/adr](docs/adr) y el plan en [PLAN.md](PLAN.md).

## Licencia

Coral © 2026 José Luis Orozco. Software libre bajo la
[GPL-3.0-only](LICENSE), con términos adicionales de la sección 7 que están
en [NOTICE](NOTICE):

- las versiones modificadas conservan la atribución de «Acerca de Coral»;
- y usan su propio nombre, icono e identificador, sin presentarse como Coral.

Las licencias de las bibliotecas que usa Coral están en
[THIRD_PARTY_LICENSES.txt](THIRD_PARTY_LICENSES.txt).
