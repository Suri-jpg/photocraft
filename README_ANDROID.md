# PhotoCraft para Android

Este port fornece um APK ARM64 para tablets Android com `eframe`/`wgpu`, entrada de caneta e toque, teclado virtual e acesso a arquivos pelo Storage Access Framework (SAF).

## Recursos

- Caneta com pressão, inclinação, orientação, borracha e botão lateral.
- Dedo separado da caneta: é possível desenhar com a caneta enquanto o dedo navega pela interface.
- Pinça com dois dedos para zoom.
- Rolagem vertical e horizontal com dois dedos.
- Long-press convertido em clique secundário.
- Teclado virtual para campos de texto e numéricos, sem duplicar caracteres entre IME e eventos de tecla.
- Abrir, salvar e escolher pastas pelo SAF, com espelhamento local e sincronização de volta para a URI `content://`.
- Clipboard de texto e modo imersivo com tratamento de safe-area.

## Gestos

Use um dedo para interagir com controles. Com dois dedos, arraste para rolar e aproxime/afaste os dedos para zoom. A caneta continua sendo tratada como dispositivo independente, inclusive quando um dedo está apoiado na tela.

## Instalação

Baixe o APK ARM64 na release correspondente e instale-o em um tablet Android 8.0 (API 26) ou posterior. O APK é assinado com uma chave de debug para builds de CI; uma distribuição de produção deve substituir essa assinatura por uma chave privada própria.

## Build local

```bash
cargo install cargo-ndk
rustup target add aarch64-linux-android
bash packaging/android/build-apk.sh
```

O script usa o Android SDK, a plataforma mais recente instalada e o NDK disponível. A Action oficial fixa Rust 1.95, API 35, Build Tools 35.0.0 e NDK 27.2.12479018 para produzir um APK reprodutível.

O port é ARM64 apenas; não há APK x86 ou armeabi-v7a neste workflow. Codecs e recursos que dependam de APIs específicas do desktop podem ter comportamento reduzido no Android.
