# Desk Livre

Acesso remoto gratuito, sem cronômetro e sem assinatura. Um app de desktop em Rust
(eframe/egui) para ver e controlar outro computador: tela, teclado, mouse, arquivos,
área de transferência e conversa.

![Tela inicial do Desk Livre](shots/now.png)

Este projeto é uma reconstrução independente das funções principais de um app de
acesso remoto. Ele não é afiliado ao AnyDesk, não usa os arquivos nem a marca do
original, e tem protocolo próprio.

## O que ele faz

- **Este computador**: mostra o endereço (`IP:porta`), um ID numérico, a senha de
  acesso não assistido e um interruptor para aceitar conexões.
- **Conectar a outro computador**: pelo endereço (com senha opcional), com listas de
  recentes e favoritos.
- **Conexão recebida**: pede Aceitar/Recusar; se a senha não assistida bater, entra
  direto.
- **Sessão remota**: vê a tela do outro computador e controla mouse e teclado, com
  botão de pausa do controle ("Controle ativo" / "Só visualizando") e tela cheia.
- **Escolha do monitor** compartilhado.
- **Arquivos**: envio e recebimento, com progresso e pasta de destino configurável.
- **Área de transferência** compartilhada (texto).
- **Conversa** (chat) durante a sessão.
- **Gravação** da sessão recebida como sequência de quadros JPEG.
- **Descoberta na rede local**: outros computadores com o app aberto aparecem sozinhos.
- **Ajustes salvos** entre execuções (nome do computador, porta, qualidade da imagem,
  senha, pasta de downloads, monitor etc.).

Sem limite de tempo por sessão, sem assinatura e sem contagem de dias de teste: o
uso dura o quanto você quiser. Uma sessão ativa por vez.

## Instalação

Baixe a última versão em **Releases**:

- `DeskLivre-<versão>-setup.exe` — instalador para Windows (cria atalhos e desinstalador);
- `DeskLivre-<versão>-portable.zip` — executável portátil, sem instalar.

## Como usar

1. Abra o app nos dois computadores.
2. Na máquina que será acessada, deixe **Aceitar conexões** ligado. Se quiser entrada
   sem pedir permissão, defina uma **senha de acesso não assistido**.
3. Na outra máquina, digite o **endereço** mostrado na primeira (por exemplo
   `192.168.0.10:7070`) e clique em **Conectar**.
4. Se a primeira máquina não tiver senha, ela mostra um pedido de permissão: clique
   em **Aceitar**.
5. Na sessão você pode trocar arquivos, copiar e colar, conversar, escolher a tela
   compartilhada e gravar.

Os dois computadores precisam estar na mesma rede, ou o computador acessado precisa
ter a porta liberada/redirecionada no roteador para conexão pela internet.

## Requisitos

- Windows 10/11 (foi onde o projeto foi construído e testado; o código usa
  bibliotecas com suporte a outros sistemas, mas só o Windows foi verificado).
- [Rust](https://rustup.rs) com Cargo (edição 2021).
- Na primeira compilação, conexão com a internet para baixar as dependências.

## Como compilar e rodar

```bash
cargo build --release
cargo run --release
```

O executável sai em `target/release/desk-livre.exe` (Windows) e o app abre como uma
janela normal.

Para rodar os testes (mecânicas, protocolo e uma sessão de loopback entre
computador local e visualizador):

```bash
cargo test
```

## Opções de linha de comando

| Opção | O que faz |
|---|---|
| `--screenshot <arquivo.png>` | Abre a janela sem roubar o foco, desenha 120 quadros, salva a imagem da janela em PNG e fecha. Usado para conferir a interface automaticamente. |

Sem a opção, o app abre normalmente.

## Rede e portas

| Uso | Valor |
|---|---|
| Porta de conexão (TCP) | `7070` (configurável nos Ajustes) |
| Descoberta local (UDP multicast) | `239.255.102.18:50001` (3 portas em volta) |
| Anúncio de descoberta | a cada 1 s; um computador some da lista após 5 s de silêncio |

Se o Firewall do Windows perguntar, permita o app em **redes privadas**. Para conectar
pela internet, libere/redirecione a porta TCP escolhida no roteador do computador
acessado.

## Segurança e privacidade

- **O tráfego é cifrado de ponta a ponta.** Cada conexão faz um handshake
  [Noise](https://noiseprotocol.org) (padrão XX: Curve25519 + ChaCha20-Poly1305 +
  BLAKE2s) com chaves efêmeras. Isso dá autenticação mútua e sigilo direto
  (*forward secrecy*): chaves antigas não decifram gravações passadas. Tela,
  arquivos, chat e área de transferência viajam dentro desse canal.
- A senha **nunca é enviada**: o outro lado manda um desafio aleatório e cada lado
  calcula `sha256(salt + senha)` (sal de 8 bytes), agora dentro do canal cifrado.
- A conexão só é aceita com permissão da pessoa, a menos que a senha não assistida
  esteja configurada. Senhas erradas têm atraso e limite de conexões simultâneas.
- A senha fica salva nas configurações locais do computador que a define
  (`%APPDATA%\DeskLivre\config.json`); proteja a conta do Windows.
- Arquivos e ajustes ficam no computador: configuração em
  `%APPDATA%\DeskLivre\config.json` e gravações em `%APPDATA%\DeskLivre\gravacoes\`.

## Limitações desta versão

- Sem relay global: a conexão é direta (mesma rede, ou internet com porta
  redirecionada) ou por descoberta na rede local.
- Sem áudio, impressora, app de celular, VPN, túnel TCP, Wake-On-LAN, shell remoto
  ou prancheta.
- Um monitor compartilhado por vez.
- A gravação é uma sequência de quadros JPEG com um log de texto, não um vídeo.
- O protocolo interno do app original não foi reconstruído; o protocolo aqui é
  próprio (JSON + JPEG sobre TCP, dentro de um canal cifrado com Noise).
- O controle remoto de ponta a ponta precisa de duas máquinas para ser verificado.
  O que foi verificado: compilação, testes automatizados e a captura da interface.

## Estrutura

```
.
├─ src/
│  ├─ main.rs       janela, opções de linha de comando e modo captura
│  ├─ app.rs        telas: início, ajustes e sessão remota
│  ├─ net.rs        hospedagem, conexão e descoberta
│  ├─ secure.rs     canal cifrado (handshake Noise XX e transporte)
│  ├─ protocol.rs   mensagens, quadros e arquivos na conexão
│  ├─ capture.rs    captura da tela e compressão JPEG
│  ├─ input.rs      mouse e teclado remotos
│  ├─ config.rs     ajustes, agenda de endereços e identidade
│  ├─ mechanics.rs  valores de projeto compartilhados
│  └─ origin.rs     fatos verificados no carregador do original (só testes)
├─ shots/           capturas da interface usadas neste README
├─ MECHANICS.md     ficha técnica: valores e endereços de função do original
├─ mechanics.json   os mesmos valores em formato legível por máquina
├─ Cargo.toml
└─ README.md
```

## Para publicar no GitHub

Na raiz do repositório (`RE-anydesk/`, com o app em `app/`):

```bash
git init
git add .
git commit -m "Desk Livre: acesso remoto gratuito e sem limite de tempo"
git branch -M main
git remote add origin https://github.com/SEU-USUARIO/desk-livre.git
git push -u origin main
git tag v0.1.0
git push origin v0.1.0
```

O `.gitignore` deixa a pasta de compilação (`target/`) fora do repositório. O
workflow `.github/workflows/release.yml` roda quando uma tag `v*` é enviada:
compila, roda os testes, gera o instalador (Inno Setup) e o zip portátil, e
publica tudo em **Releases** automaticamente.

## Documentação técnica

`MECHANICS.md` registra o que foi lido no programa original (inclusive o
desempacotamento do carregador e as funções que leem cada configuração), com os
endereços. `mechanics.json` tem os valores em formato de máquina, com fonte ou
marcação de estimativa. Os testes do projeto comparam os dois com o código.

## Contribuindo

Sugestões e correções são bem-vindas: abra uma issue ou um pull request. Se for
mudar valores de comportamento, atualize `mechanics.json`, `MECHANICS.md` e
`mechanics.rs` juntos (os testes cobram essa consistência).

## Licença

MIT. Veja o arquivo `LICENSE` na raiz do repositório.
