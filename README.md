# Desk Livre

Acesso remoto gratuito e sem limite de tempo: veja e controle outro computador
(tela, teclado, mouse, arquivos, área de transferência e conversa), com conexão
direta entre as máquinas e tráfego cifrado.

![Tela inicial do Desk Livre](app/shots/now.png)

Este projeto é uma reconstrução independente das funções principais de um app de
acesso remoto. Ele não é afiliado ao AnyDesk, não usa os arquivos nem a marca do
original, e tem protocolo próprio (JSON + JPEG sobre TCP dentro de um canal
[Noise](https://noiseprotocol.org)).

## Baixar e instalar

Pegue a última versão em **Releases**:

- `DeskLivre-<versão>-setup.exe` — instalador Windows;
- `DeskLivre-<versão>-portable.zip` — executável portátil.

## Compilar

```bash
cd app
cargo build --release      # gera app/target/release/desk-livre.exe
cargo test                 # testes automatizados
```

Requisitos: Windows 10/11 e Rust (edição 2021).

## Gerar o instalador

Com o [Inno Setup 6](https://jrsoftware.org/isinfo.php) instalado, na raiz:

```powershell
powershell -ExecutionPolicy Bypass -File scripts\build-release.ps1
```

Isso roda os testes, compila o release e gera em `dist/` o instalador
(`DeskLivre-0.1.0-setup.exe`) e o zip portátil. Para gerar só o instalador:

```powershell
ISCC.exe installer\DeskLivre.iss
```

## Estrutura

```
app/        o aplicativo em Rust (eframe/egui)
installer/  script do instalador (Inno Setup)
.github/    workflow que publica a release ao enviar uma tag v*
LICENSE     MIT
```

Documentação completa do app: [app/README.md](app/README.md).

## Licença

MIT.
