# Central de Impressoras

Programa simples para gerenciar impressoras e scanners: ver o estado de cada
impressora, acompanhar trabalhos pendentes, consultar o histórico e (em breve)
digitalizar documentos — tudo no mesmo lugar.

> Estado atual: MVP em andamento, funcionando no Linux com CUPS e SANE.
>
> - Impressão: impressoras, trabalhos pendentes e histórico.
> - Digitalização: várias páginas num documento, salvo em PDF, JPEG ou PNG
>   em `~/Documentos/Digitalizações`.

## Estrutura

```
crates/
├── core/   lógica sem interface: modelos, backend CUPS (IPP puro)
└── app/    interface gráfica em GPUI
third_party/  dependências com patch local (veja o README de lá)
```

A interface só conversa com o núcleo pela trait `PrintBackend`. Assim, o
backend local pode ser trocado pelo do Windows ou por um remoto (modo
servidor) sem mexer na interface.

## Rodando (Linux)

Requisitos: Rust estável, CUPS ativo, SANE (`libsane`) e GPU com Vulkan.
Para scanners de rede, recomenda-se também o `sane-airscan`.

```sh
cargo run -p central-impressoras                    # interface gráfica
cargo run -p central-impressoras -- --digitalizar   # abre direto na digitalização
cargo run -p central-core --example listar          # impressoras e trabalhos no terminal
cargo run -p central-core --example digitalizar -- saida.pdf 150
cargo test --workspace
```

## Licença

GNU Affero General Public License v3.0 ou posterior. Veja [LICENSE](LICENSE).
