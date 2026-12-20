# INFINITY

*Don't program instructions. Program intentions.*

INFINITY è un linguaggio a tipizzazione statica con una grammatica propria, un compilatore in Rust e una macchina virtuale per bytecode portabile. I sorgenti usano l’estensione `.inf`.

```infinity
intent even_at_least(x: Int) -> Int {
    requires x >= 0;
    candidate x;
    candidate x + 1;
    ensures result >= x;
    ensures result % 2 == 0;
}

fn main() -> Int {
    even_at_least(41)
}
```

L’intenzione seleziona il primo candidato che soddisfa tutte le postcondizioni. In questo esempio restituisce `42`.

## Avvio rapido

Richiede Rust 1.85 o successivo e Cargo. Esegui questi comandi dalla radice del repository.

```sh
cargo install --locked --path crates/infinity-cli
infinity run examples/intentions.inf
infinity verify examples/intentions.inf even_at_least --int -2 40
infinity build examples/language.inf -o language.ifbc
infinity run language.ifbc
```

I comandi restituiscono rispettivamente `42`, un rapporto con 41 casi ammessi e 2 esclusi, un file bytecode e infine `52`.

| Comando | Uso |
| --- | --- |
| `infinity check <sorgente>` | Analizza sintassi, tipi, contratti e bytecode generato |
| `infinity run <sorgente o .ifbc>` | Esegue `main` e stampa il risultato se diverso da `Unit` |
| `infinity build <sorgente> -o app.ifbc` | Genera bytecode con intestazione di versione |
| `infinity emit-ir <sorgente>` | Mostra l’IR simbolico prima dell’ottimizzazione |
| `infinity verify <sorgente> <intenzione> [--int MIN MAX]` | Verifica tutti i casi del dominio finito dichiarato |
| `infinity new <directory>` | Crea un progetto locale con `Infinity.toml` e `src/main.inf` |
| `infinity lsp` | Avvia il server LSP su stdio con diagnostica UTF-16 |

Nei comandi per sorgenti puoi passare il percorso di un file `.inf` o la directory di un progetto.

## Linguaggio e runtime

- `let` immutabile, `let mut`, assegnazioni, cicli `while`, espressioni `if` e blocchi con valore finale.
- Funzioni, inferenza locale, generics, struct, enum, trait con dispatch statico, closure e moduli inline.
- `Option<T>`, `Result<T, E>` e pattern matching esaustivo. Gli errori attesi possono essere rappresentati esplicitamente come dati.
- `intent` con precondizioni, candidati e postcondizioni. La verifica esaustiva supporta `Bool`, `Unit` e intervalli limitati di `Int`.
- `async fn`, `await` e `join` per task a esecuzione differita e concorrenza strutturata con risorse limitate.
- Built-in `infer` con risultato tipizzato. L’host configura l’eseguibile che effettua l’inferenza.
- Folding delle costanti e specializzazione dei siti aritmetici frequenti osservati dalla VM. `run --profile` mostra i contatori e `run --no-opt` disabilita entrambe le ottimizzazioni quando parte dal sorgente.

## Integrazione con un modello

`infer(prompt)` restituisce `Result<String, String>`. Il provider predefinito restituisce `Err("AI provider is disabled")`. Con `--ai-command`, l’host sceglie un programma che legge un prompt UTF-8 dallo standard input e scrive la risposta UTF-8 sullo standard output, terminando con codice di uscita zero.

```sh
infinity run examples/ai.inf --ai-command /path/to/model-adapter --ai-arg model-name
```

Su Windows il percorso punta a un eseguibile `.exe`. Il protocollo accetta fino a 64 KiB di input e output e la CLI limita ogni chiamata a 30 secondi. Prompt e risposte sono dati. La sorgente INFINITY non ha un’API per scegliere o avviare eseguibili.

## Stato della versione 0.1.0

Il backend disponibile produce bytecode. La verifica copre domini finiti dichiarati e la concorrenza è esposta attraverso `await` e `join`. I pacchetti sono locali, i moduli sono inline e il server LSP fornisce diagnostica. L’inferenza AI richiede un provider configurato dall’host.

- [Specifica e grammatica](docs/language.md)
- [Architettura e responsabilità dei 16 crate](docs/architecture.md)
- [Esempi](examples)

```sh
cargo fmt --all --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
cargo doc --locked --workspace --no-deps
```
