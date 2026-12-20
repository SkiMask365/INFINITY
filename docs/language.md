# Specifica di INFINITY 0.1

Il sorgente è UTF-8. Gli identificatori sono ASCII e iniziano con una lettera o un underscore. L’identificatore isolato `_` è riservato ai pattern. `//` apre un commento fino alla fine della riga. Le stringhe letterali contengono caratteri Unicode e supportano gli escape `\n`, `\r`, `\t`, `\"` e `\\`.

## Dichiarazioni

```ebnf
program     = { item } ;
item        = function | intention | record | enumeration | module | trait | implementation ;
function    = signature block ;
signature   = [ "async" ] "fn" name typeparams "(" [ params ] ")" [ "->" type ] ;
intention   = "intent" name typeparams "(" [ params ] ")" [ "->" type ]
              "{" { ("requires" | "candidate" | "ensures") expr ";" } "}" ;
record      = "struct" name typeparams "{" [ params ] "}" ;
enumeration = "enum" name typeparams "{" variant { "," variant } [ "," ] "}" ;
variant     = name [ "(" [ types ] ")" ] ;
module      = "mod" name "{" program "}" ;
trait       = "trait" name "{" { signature ";" } "}" ;
implementation = "impl" path "for" type "{" { function } "}" ;
typeparams  = [ "<" [ name { "," name } [ "," ] ] ">" ] ;
params      = name ":" type { "," name ":" type } [ "," ] ;
type        = path [ "<" [ types ] ">" ] | "fn" "(" [ types ] ")" "->" type ;
types       = type { "," type } [ "," ] ;
path        = name { "::" name } ;
```

Le dichiarazioni di un modulo sono risolte nel modulo corrente e poi rispetto alla radice. I percorsi qualificati permettono l’accesso agli altri moduli. Le firme vengono raccolte prima dei corpi. Sono ammesse chiamate in avanti e ricorsione, nei limiti del runtime.

Le funzioni possono dichiarare parametri di tipo, rigidi all’interno del corpo. La chiamata li inferisce dagli argomenti e dal tipo atteso, con sintassi esplicita `id::<Int>(2)` quando serve. L’inferenza è locale. Parametri di funzioni e closure hanno un’annotazione. L’assenza di un tipo di ritorno in una funzione dichiara `Unit`. Per una closure, il tipo di ritorno può essere inferito.

Il costruttore `Point(2, 3)` usa l’ordine dei campi dichiarati. `p.x` accede al campo. `Reading::Available(12)` costruisce una variante. Le forme brevi `Some`, `None`, `Ok` ed `Err` fanno parte del preludio. Un costruttore senza informazioni sufficienti richiede il tipo atteso o un argomento di tipo esplicito, per esempio `let value: Option<Int> = None();`.

Una firma di trait ha come primo parametro `Self` e non dichiara propri parametri di tipo. Ogni blocco `impl` associa il trait a un tipo concreto e fornisce tutte le firme. `Score::score(value)` seleziona l’implementazione dal tipo statico del primo argomento.

## Espressioni e stato

```ebnf
block       = "{" { statement } [ expr ] "}" ;
statement   = "let" [ "mut" ] name [ ":" type ] "=" expr ";"
            | name "=" expr ";" | "while" expr block | expr ";" ;
prefix      = literal | path | "(" expr ")" | block
            | ("!" | "-" | "await") expr
            | "if" expr block [ "else" (block | if-expression) ]
            | "match" expr "{" arm { "," arm } [ "," ] "}"
            | ("||" | "|" [ params ] "|") [ "->" type ] block ;
postfix     = [ "::" "<" [ types ] ">" ] "(" [ expressions ] ")" | "." name ;
arm         = pattern "=>" expr ;
pattern     = "_" | literal | name | path "(" [ bindings ] ")" | qualified-path ;
bindings    = (name | "_") { "," (name | "_") } [ "," ] ;
```

Un blocco restituisce il valore dell’espressione finale senza punto e virgola, oppure `Unit` se termina con uno statement. L’assegnazione aggiorna un legame dichiarato con `let mut`. Lo shadowing è consentito in blocchi annidati. Le closure catturano per valore uno snapshot dell’ambiente visibile. I legami catturati sono immutabili dentro la closure.

| Precedenza, dalla più alta | Operatori |
| --- | --- |
| Postfissa | chiamata, accesso a campo |
| Prefissa | `!`, `-`, `await` |
| Moltiplicativa | `*`, `/`, `%` |
| Additiva | `+`, `-` |
| Relazionale | `<`, `<=`, `>`, `>=` |
| Uguaglianza | `==`, `!=` |
| Logica | `&&`, poi `\|\|` |

Gli operatori binari di uguale precedenza sono associativi a sinistra. `&&` e `||` sono a cortocircuito. Argomenti e operandi si valutano da sinistra a destra. `Int` è un intero con segno a 64 bit con overflow e divisione per zero rilevati a runtime. `Bool` ha i valori `true` e `false`. `String` contiene UTF-8 e `len` conta gli scalari Unicode. `Unit` ha il solo valore `()`. L’uguaglianza è definita sui quattro tipi primitivi.

Il matching sceglie il primo braccio applicabile. Tutte le varianti di un enum e tutti i casi di `Bool` devono essere coperti, eventualmente tramite un pattern irrefutabile. Un nome semplice è un binding. Usa `None()` o `Option::None` per riconoscere una variante senza payload. I payload supportano pattern piatti con binding e wildcard.

## Intenzioni e verifica

1. Il runtime valuta le clausole `requires` nell’ordine dichiarato. Una clausola falsa rifiuta la chiamata.
2. Il runtime valuta i candidati uno per volta nell’ordine dichiarato. Ogni valore viene assegnato al legame immutabile `result`, disponibile nelle postcondizioni.
3. Il runtime restituisce il primo valore che rende vere tutte le clausole `ensures`. Se nessun candidato le soddisfa, l’esecuzione termina con un errore. Un trap durante una clausola o un candidato interrompe la valutazione.

I candidati, i predicati e le funzioni che chiamano transitivamente sono sincroni. Il compilatore rifiuta output, inferenza AI, chiamate indirette e operazioni sui task nel loro grafo di chiamata.

`verify` esegue tutte le combinazioni del dominio dichiarato, fino a 1.024 combinazioni. `Bool` e `Unit` sono enumerati interamente. Per `Int` serve un intervallo inclusivo. L’esito separa gli input ammessi da quelli esclusi dalle precondizioni della chiamata verificata. Un trap, anche per esaurimento del budget, impedisce la verifica e mostra l’input. Un dominio con zero casi ammessi non produce un esito positivo. La garanzia vale per il dominio verificato e le semantiche di questa VM.

## Task e AI

`async fn f() -> T` restituisce `Task<T>` alla chiamata. Il corpo inizia quando il task viene atteso. Ogni `await` esegue nuovamente un task riutilizzato. `await` è disponibile in `main` e nelle funzioni asincrone. `join(a, b)` restituisce un task che attende entrambi i figli, con risultati in `Pair<A, B>`. Quando sono disponibili worker, i figli possono procedere in parallelo. L’output di `print` viene raccolto nell’ordine sinistra-destra.

Il preludio espone `print<T>(T) -> Unit`, `assert(Bool) -> Unit`, `len(String) -> Int`, `infer(String) -> Result<String, String>` e `join`. Il provider AI è una dipendenza esplicita dell’host. Le risposte sono testo gestito tramite `Result` e i programmi possono validarlo con normali funzioni INFINITY.
