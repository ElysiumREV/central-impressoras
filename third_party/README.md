# Dependências com patch local

## xattr 0.2.3

Usada indiretamente pelo `gpui` (via `zed-async-tar`). A versão publicada não
compila com `libc >= 0.2.190`, que removeu a constante `ENOATTR` no Linux.
O patch (em `src/sys/mod.rs`) usa `ENODATA`, que é o mesmo valor no Linux.

Remover este diretório e o `[patch.crates-io]` do `Cargo.toml` assim que o
`gpui` deixar de depender do `xattr 0.2`.
