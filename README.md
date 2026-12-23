# Central de Impressoras

Programa simples para gerenciar impressoras e scanners: ver o estado de cada
impressora, acompanhar trabalhos pendentes, consultar o histórico e digitalizar
documentos — tudo no mesmo lugar.

> Estado atual: MVP em andamento, funcionando no Linux com CUPS e SANE.
>
> - Impressão: impressoras, trabalhos pendentes e histórico.
> - Digitalização: várias páginas num documento, salvo em PDF, JPEG ou PNG
>   em `~/Documentos/Digitalizações`.
> - Atualizações: verifica novas versões no GitHub Releases e atualiza o
>   próprio binário com verificação SHA-256.

## Instalação (Linux x86_64)

Requisitos em tempo de execução: CUPS ativo, SANE (`libsane`) e GPU com Vulkan.
Para scanners de rede, recomenda-se também o `sane-airscan`.

Baixe o arquivo `central-impressoras-linux-x86_64.tar.gz` na página de
[Releases](https://github.com/ElysiumREV/central-impressoras/releases), extraia
em uma pasta do usuário (por exemplo `~/.local/bin`) e execute:

```sh
tar -xzf central-impressoras-linux-x86_64.tar.gz
./central-impressoras
```

Quando instalado em uma pasta com permissão de escrita do usuário, o próprio
programa avisa quando há nova versão e oferece atualização em um clique no
cabeçalho.

## Estrutura

```
crates/
├── core/   lógica sem interface: modelos, backend CUPS (IPP puro), SANE e atualizador
└── app/    interface gráfica em GPUI
third_party/  dependências com patch local (veja o README de lá)
```

A interface só conversa com o núcleo pelas traits `PrintBackend` e
`ScanBackend`. Assim, os backends locais podem ser trocados pelos do Windows ou
por remotos (modo servidor) sem mexer na interface.

## Compilando do código-fonte (Linux)

Requisitos: Rust estável, CUPS ativo, SANE (`libsane`), bibliotecas de
desenvolvimento do XCB/Wayland/xkbcommon/fontconfig e GPU com Vulkan.

```sh
cargo run -p central-impressoras                    # interface gráfica
cargo run -p central-impressoras -- --digitalizar   # abre direto na digitalização
cargo run -p central-impressoras -- --version       # mostra a versão
cargo run -p central-core --example listar          # impressoras e trabalhos no terminal
cargo run -p central-core --example digitalizar -- saida.pdf 150
cargo test --workspace
```

## Licença

GNU Affero General Public License v3.0 ou posterior. Veja [LICENSE](LICENSE).
