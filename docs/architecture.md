# Architettura

```text
.inf → Lexer → Parser → AST
     → risoluzione e controllo dei tipi → HIR
     → IR a stack con etichette → folding delle costanti
     → bytecode rilocato e validato (.ifbc) → VM → valori o diagnostica
```

L’AST conserva la struttura sintattica e gli intervalli UTF-8. L’analisi semantica raccoglie prima le dichiarazioni, risolve nomi e scope, unifica i tipi e assegna slot ai legami. L’HIR materializza costruttori, campi, chiamate risolte, catture e pattern. I generics usano tipi rigidi durante il controllo e valori gestiti condivisi a runtime.

L’IR usa istruzioni a stack con etichette simboliche e mantiene gli intervalli di origine. Il backend risolve le etichette in indici di istruzione, controlla il grafo di controllo e scrive un’intestazione di formato seguita da dati JSON. Il validatore verifica operandi strutturali, arità, frame, salti e altezze di stack, oltre alle restrizioni di purezza delle intenzioni. La VM verifica dinamicamente le operazioni sui valori. La CLI di verifica ricompila il sorgente prima dell’enumerazione.

| Crate | Responsabilità e API principale |
| --- | --- |
| `infinity-lexer` | `lex` produce token e intervalli UTF-8 |
| `infinity-parser` | `parse` implementa dichiarazioni ricorsive e parsing Pratt |
| `infinity-ast` | Nodi del sorgente, `Span` e `Diagnostic` |
| `infinity-hir` | Programma controllato, slot, chiamate, pattern e contratti |
| `infinity-types` | `Type`, sostituzione generica e unificazione locale |
| `infinity-semantics` | `analyze` risolve i simboli e abbassa l’AST a HIR |
| `infinity-ir` | `lower` genera istruzioni a stack con etichette |
| `infinity-optimizer` | `optimize` piega le costanti e preserva i trap |
| `infinity-codegen` | `emit`, validazione e serializzazione del bytecode |
| `infinity-runtime` | Valori condivisi e aritmetica controllata |
| `infinity-vm` | `execute`, frame, task strutturati e profilazione adattiva |
| `infinity-verify` | `verify` enumera domini finiti e segnala i controesempi operativi |
| `infinity-ai` | Trait `Provider`, provider disabilitato e bridge verso processi |
| `infinity-stdlib` | `invoke` implementa le primitive del preludio |
| `infinity-cli` | Driver `infinity` per compilazione, esecuzione e strumenti |
| `infinity-lsp` | `serve` implementa framing JSON-RPC e diagnostica su stdio |
| `infinity-package` | Manifesto locale `Infinity.toml`, entry point e scaffolding |

## Esecuzione e risorse

La workspace vieta `unsafe`. I valori composti sono immutabili e condivisi via `Arc`. Le scritture sulle variabili aggiornano gli slot del frame. L’aritmetica usa le stesse operazioni controllate nella VM e nel folding.

La VM impiega un budget condiviso di istruzioni, un limite per la profondità di chiamate, task e valori, e un massimo di worker sotto scope. Un `join` attende i figli prima di propagare l’esito al chiamante. L’output è bufferizzato. La concorrenza dei figli può modificare l’ordine in cui l’host riceve richieste AI, mentre l’output generato da `print` è unito in ordine posizionale. Il budget di istruzioni non misura il tempo richiesto dall’host per rispondere.

La specializzazione adattiva avviene a runtime. Dopo otto esecuzioni osservate con due interi allo stesso indirizzo, la VM seleziona il percorso aritmetico per interi quando i valori hanno lo stesso tipo. Il percorso usa gli stessi controlli del dispatch generico.

## Confini della versione

Il backend 0.1 supporta `.ifbc` versione 1. Il formato e le API dei crate sono sperimentali. La verifica è esaustiva sui domini finiti supportati. Il provider AI gira con i permessi del processo che lo avvia. Il server LSP offre sincronizzazione completa del documento e diagnostica. I pacchetti locali non dipendono da un registro.

### Riferimenti esterni

- [Cargo Workspace e resolver 3](https://doc.rust-lang.org/edition-guide/rust-2024/cargo-resolver.html)
- [Language Server Protocol 3.17](https://microsoft.github.io/language-server-protocol/specifications/lsp/3.17/specification/)
