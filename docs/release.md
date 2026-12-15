# Publicar Coral

## Para tu Mac

```bash
script/bundle
```

Deja `target/release/Coral.app` y `target/release/Coral-<versión>.dmg`.
La app va firmada «ad hoc»: abre en el Mac donde se construyó. En otro
Mac, macOS la bloquea hasta firmarla y notarizarla.

El icono sale de `design/icon/icon.svg`; el script lo dibuja con Google
Chrome y genera todos los tamaños.

## Para otras personas: firma y notarización

Hace falta una cuenta de Apple Developer (99 USD al año).

1. En Xcode → Settings → Accounts, crea un certificado
   «Developer ID Application». Compruébalo con:

   ```bash
   security find-identity -v -p codesigning
   ```

2. Guarda una vez las credenciales de notarización en el llavero (pide
   una contraseña de app en appleid.apple.com):

   ```bash
   xcrun notarytool store-credentials coral --apple-id TU_CORREO --team-id TU_EQUIPO
   ```

3. Construye, firma, notariza y grapa:

   ```bash
   CORAL_SIGN_IDENTITY="Developer ID Application: Tu Nombre (TU_EQUIPO)" \
   CORAL_NOTARY_PROFILE=coral script/bundle
   ```

Los permisos de `script/coral.entitlements` mantienen funcionando los
programas que se lanzan desde la terminal con el «hardened runtime».
