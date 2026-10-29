# 第12段階bootstrap compiler

このディレクトリには、最初に実行可能になったセルフホスト用の小さなコンパイラを置く。
まずRust版コンパイラでBFC製コンパイラをBrainfuckへ変換し、そのBrainfuckプログラムで
初期実装第1〜12段階のBFCをBrainfuckへ変換する。

生成BFの物理配置・call/return・portal規約は[ABI-selfhost.md](../../ABI-selfhost.md)に定義する。
Rust製backendとの共通点・違いと、CIR経由でどちらのABIになるかは[ABI.md](../../ABI.md)を参照。
実装を変更する際の座標・レコード・portalの寿命と読み順は[INTERNALS.md](INTERNALS.md)を参照。

## ファイル構成

コンパイラ本体は役割ごとに分割している。

- `compiler/00_definitions.bfc`: production定数、token型、global状態
- `compiler/00_legacy_stage4.bfc`: 内部test専用の旧direct parser状態
- `compiler/01_common.bfc`: エラー終了、文字分類、小さな算術補助
- `compiler/01_diagnostics.bfc`: 診断文、入力位置、tokenと名前の表示
- `compiler/02_lexer.bfc`: streaming字句解析
- `compiler/03_symbols.bfc`: keyword判定とtoken消費
- `compiler/03_legacy_symbols.bfc`: 内部test専用の旧scalar symbol table
- `compiler/04_codegen.bfc`: productionと旧parserで共有するBrainfuck出力primitive
- `compiler/04_legacy_codegen.bfc`: 内部test専用の旧direct codegen helper
- `compiler/05_parser.bfc`: 内部test専用の第1〜4段階direct parser
- `compiler/06_arena.bfc`: 24-bit bank/page/slot handle、packed arena、identifier intern
- `compiler/07_ast_parser.bfc`: 第12段階surface syntaxのfull AST構築
- `compiler/07_macro_expansion.bfc`: block macroの検証、衛生的AST複製、nested展開
- `compiler/08_semantic.bfc`: nominal型layout、function収集、名前解決、型検査
- `compiler/09_continuation_ir.bfc`: typed ASTからContinuation IRへのlowering
- `compiler/09_wide_offsets.bfc`: large global専用の3-byte offset構築
- `compiler/09_ir_records.bfc`: IRレコードの用途別field名、dispatch ID・address・contextの読み書き
- `compiler/09_bf_profile.bfc`: 軽量BFCDBG2の関数名・continuation・ABIマーカー
- `compiler/10_abi_layout.bfc`: BFの抽象ABI slotと共有wire packetの配置・寿命
- `compiler/10_abi_codegen.bfc`: static global、uniform frame、aggregate outbox ABI
- `compiler/10_portal_codegen.bfc`: portal要求の分割、配列accessorとpage/payload操作
- `compiler/10_portal_wide.bfc`: 24-bit global portalのbank選択・carry・帰路
- `compiler/10_portal_wire.bfc`: 専用規約によるcaller⇄配列の共有搬送
- `compiler/10_dispatch_bytes.bfc` / `10_dispatch_bits.bfc`: 連結時に選ぶPC配置とdispatcher
- `compiler/main.bfc`: production標準入出力とentry point

BF上で動くBFC製コンパイラの入力は1本のbyte streamなので、セルフコンパイル時は連結して渡す。
`scripts/concat-stage2-compiler.sh main`がproduction sourceを連結し、各ファイル境界へ改行を補う。
byte/bitのmoduleは同じinterfaceを実装するため、全ファイルを単純にcatせずこのscriptを使う。

### 既定targetと互換target

既定は256KiBの左向きstackとbit dispatcher。最大16bit・必要幅だけのPC列と破壊的bit treeを使う。
追加flagなしでこのtargetを選ぶ。nibble搬送は独立しており、既定OFF。

```sh
scripts/concat-stage2-compiler.sh profile > tmp/compiler-left-bit.bfc
scripts/concat-stage2-compiler.sh profile --enable-nibble-transfer > tmp/compiler-left-bit-nibble.bfc
scripts/concat-stage2-compiler.sh profile --disable-left-stack > tmp/compiler-right-bit.bfc
scripts/concat-stage2-compiler.sh profile --disable-bit-dispatch > tmp/compiler-right-byte.bfc
```

これらはselfhostのBF backend用で、Rust compilerのCLIへ渡すflagではない。
`--stack-kib=N`で左stackの容量を変えられる。`--enable-left-stack`／`--enable-bit-dispatch`も互換のため残す。
左stackの有効化はbitも有効にし、bitの無効化はstackを右向きに戻す。指定順に適用する。
bit版は通常frameの常設PCをsaved resume＋zeroへ詰め、
current/next PCとscratchをfree frontier packetへ共用する。portalは別の64-cell header（14bit以上は128-cell）を使う。
PCを必要幅内で反転してone-first treeを生成し、packet headを唯一のelse guardへ共用する。
配置は[ABI-selfhost.md](../../ABI-selfhost.md#選択式bit-pc-dispatcher)を参照。

### 巨大なBF出力を短縮する

`main`の代わりに`compressed`を指定すると、セルフホストコンパイラ自身が
`@BFCRLE2;`付きの可逆な短縮BFを出力する。run countは小文字の十六進数で、
通常BFの命令列は変更しない。Rust側のinterpreterは`@BFCRLE1;`の十進形式も
引き続き受理する。
Rust側の`--compressed-bf`は「コンパイラを実装するBF」の圧縮、
`compressed`エントリは「そのコンパイラが生成するBF」の圧縮で、独立している。

```sh
scripts/concat-stage2-compiler.sh compressed > "$run_dir/stage2-compiler.bfc"
cargo run --release -p bf-compiler -- --unlimited-tape --compressed-bf \
  --profile-map-output "$run_dir/tmp.bfmap.json" --profile-granularity continuation \
  "$run_dir/stage2-compiler.bfc" > "$run_dir/tmp.bf"
```

あとは従来通りinterpreterで実行できる。BFとprofile mapは必ずセットで再生成する。
Rust backendはframe/global間のbyte搬送を既定でunaryにする。
従来の搬送を比較する場合は上のRustコンパイラに`--enable-nibble-transfer`を追加する。
RemoteTransferを使わないBF処理系向けに、値の分解で往復のBF命令数を抑える選択肢である。
Rust側のflagはRustが生成するBFに適用する。
stage2コンパイラ自身のBF backendにもnibble搬送を選ぶ場合は、ソース連結時に指定する。

```sh
scripts/concat-stage2-compiler.sh profile --enable-nibble-transfer > "$run_dir/stage2-compiler.bfc"
```

`main`・`compressed`・`profile`・`test`と組み合わせられ、既定はOFF。
連結したsourceの`const cell NIBBLE_BF_TRANSFER`が生成方式を選ぶため、自己コンパイルの次段でも
同じ設定を使うなら、そのsourceを入力する。Rust側の同名flagとは独立している。
global→frameのcopyと、共有portalの要求payload・offset low byte・load結果を二つのnibbleに分解し、
値に応じたstack往復を最大255回から最大30回へ抑える。通常のtransfer/remote-transfer一括実行が
使える処理系では分解費用が負担になりうる。RLE命令数を減らすための選択肢である。
frame幅は変えず、anchor手前に6-cellの共有static scratchを追加する。分解部分のコードは固定サイズ。
portal load結果はpage headerのscratchで直接分解し、anchorへの中間搬送を省く。
high byteとpage間payloadの搬送、配列offset/windowのbase-16移動は従来の方式を使う。

`cir --enable-nibble-transfer`の出力CIRはflagなしと同じ。BF生成方式はCIRへ保存しないので、
CIRからRustのBF backendで生成するときはRust側へ`--enable-nibble-transfer`を指定する。
検証は`python3 scripts/verify-selfhost-nibble.py --compiler <bfc> --interpreter <bf-interpreter>`。
全byte、再帰、共有portal、各出力形式、公開CIR、selfhost生成BFコンパイラで照合する。

コンパイラ実行のprofile mapと、生成されたプログラムのmapは別物である。
`main`/`compressed`はprofile markerを生成しない。生成BFを計測するときは、以下の`profile` entryを使う。
入力は引き続きBFCソースであり、BFCRLEをBFCとして再入力するものではない。
`main`で通常BFを、`cir`でbinary CIRを出す経路も引き続き使用できる。

検証は`python3 scripts/verify-selfhost-compressed.py --compiler <bfc> --interpreter <bf-interpreter>`。
展開せずrunの回数を比較し、巨大な通常BFをSSDへ保存しない。
`00_legacy_stage4.bfc`、`03_legacy_symbols.bfc`、`04_legacy_codegen.bfc`、`05_parser.bfc`はproductionの
到達可能性に関与しないため除外する。`test` entryだけは旧回帰を維持するためこれらも連結する。
`cir` entryではBF primitive・serializer・ABI backendも除外し、使わないBF出力処理を
コンパイラ自身の入力に含めない。

### selfhostが生成するBFの軽量profile

`profile` entryはBFCRLE2圧縮とBFCDBG2コメントを一緒に出力する。
Rustの`--run-ir`でBFC製コンパイラを実行しても、BFを生成するのはselfhost backendである。
Rust製backendのprofile mapや行番号情報は必要ない。

```sh
run_dir=$(mktemp -d ./tmp/selfhost-profile.XXXXXX)
scripts/concat-stage2-compiler.sh profile > "$run_dir/compiler.bfc"
target/release/bfc --run-ir --disable-function-inline "$run_dir/compiler.bfc" \
  < selfhost/stage2/examples/stage5_functions.bfc > "$run_dir/program.bf"
target/release/bf-interpreter --accept-embedded-profile \
  --profile-format json --profile-output "$run_dir/profile.json" \
  --progress-interval 10s "$run_dir/program.bf" < /dev/null
python3 scripts/summarize-selfhost-profile.py --report "$run_dir/profile.json" \
  --output "$run_dir/summary.txt"
```

`--disable-function-inline`は繰り返し検証時のRust側lowering時間を抑える指定で、selfhost backendの
生成命令列には影響しない。
コンパイラ自体をBFとして動かす場合も、同じ`compiler.bfc`をRustの`--compressed-bf`
でコンパイルし、そのBFへ対象ソースを入力すればよい。巨大なコンパイラ/対象には
従来どおり`--unlimited-tape`を付ける。

BFCDBG2では既定で1 ms samplingを使う。`--profile-mode counters`/`exact`も指定できるが、
まずsamplingで候補を探し、小さい入力で詳細counterを取る。
sampleの時間はRust interpreter上の推定時間であり、展開BF命令数の多さとは異なる。
JSONの各siteには`static_bf_instructions`（直接帰属する静的命令数）と
`inclusive_static_bf_instructions`（子も含む静的命令数）を載せる。
関数/continuationのinclusive時間は生成コードの階層を集計した値で、calleeの実行時間を含む
call-stack profileではない。IDはartifact内だけで有効で、異なるcompiler版では関数名も確認する。

periodic/SIGINT時の`bf-progress-hot`には関数名も表示する。中断時はstderrのsnapshotを利用する。
通常の最終JSONは完走時だけ保存されるため、途中の上位を全実行の比率とは扱わない。

形式は以下の通り。すべてBF命令を含まないコメントで、opt-inなしでも命令列は変わらない。

| record | 意味 |
|---|---|
| `@BFCDBG2;` | optional BFCRLE header直後のprofile header |
| `@Fhhhh:hex_utf8_name;` | 関数entryの16-bit continuation IDと関数名。関数ごとに一度 |
| `@ENDDBG;` | 関数定義の終わり。関数定義は省略可能 |
| `@Chhhh;` | continuationの本体へ切り替え。IDは非ゼロの4桁16進 |
| `@P0;` | 現在のcontinuation本体へ戻す。contextがなければroot |
| `@P1;` | 共通dispatcher/countdown。continuation contextも解除 |
| `@P2;` | 現在のcontinuation配下のcompare |
| `@P3;` | 現在のcontinuation配下のcall |
| `@P4;` | 現在のcontinuation配下のreturn |

関数entryはID空間を区切る。BF上のcase出力順には依存しない。caseのguardと選択処理は
dispatcher、本体とterminatorはcontinuationへ帰属させ、未選択caseを実行したとは数えない。
最適化で複数siteが統合された命令は従来どおり共通祖先へ帰属し、
`mixed_provenance_native_operations`で確認できる。`profile_block_executions`はcontinuation呼出回数ではない。

BFCDBG2から作る内部map/reportはversion 2で、`hash_kind: "encoded_source"`のFNV-1aを使う。
命令数は展開後の値だが、hashはコメントと圧縮headerを含むファイルの全byteを対象とする。
これにより読み込み/検証は圧縮byte数とrun数に比例し、長いrunを展開しない。
従来のsidecar/DBG1はversion 1、`expanded_bf`のidentityを維持する。両者のhashは比較できない。

検証は次のコマンドで行う。全exampleの生成命令列・実行結果・最適化counter、未選択関数、
256をまたぐcontinuation ID、既定samplingを確認する。オプションで実行overheadと、
BF上で動くコンパイラとの一致も調べる。`--output-dir <新しいdirectory>`で生成物とJSONを保存できる。

```sh
python3 scripts/verify-selfhost-profile.py \
  --compiler target/release/bfc --interpreter target/release/bf-interpreter \
  --benchmark --bf-bootstrap
```

2026-09-26の小規模検証では、hot loopのexecute中央値（5回）は計測なし0.504秒、sampling付き
0.550秒（約9.0%増）だった。BF上でのコンパイル自体のexecute中央値（3回）は、markerなし/ありで
helloが0.02931/0.02979秒、stage5_functionsが0.17440/0.17693秒（約1.5〜1.6%増）。
全18 exampleと追加fixtureで生成命令列・実行結果・最適化counterを確認した。
これは小さい入力での結果であり、full selfhostのoverheadを示すものではない。

## BFCで記述した内部テスト

productionの`main.bfc`を結合せず、代わりに`tests/test.bfc`と各`*_test.bfc`を結合すると、
BFC製コンパイラ自身の内部テストprogramになる。`test.bfc`の`main`には、各ファイルで定義した
test関数の呼出しだけを手動で列挙する。test登録用のmacroや新しい言語機能は追加しない。

```console
scripts/concat-stage2-compiler.sh test > stage2-tests.bfc
bfc --unlimited-tape stage2-tests.bfc > stage2-tests.bf
bf-interpreter --unlimited-tape stage2-tests.bf
```

`main.bfc`は`read_character`と`compiler_output!`を実際の`input()`と`output()`へ接続する。
`test.bfc`は同じ名前の入力関数と出力macroを埋め込みsourceとcapture bufferへ接続するため、
production実装を変えずに次をBF上で検証できる。

- 文字分類と16進digit変換
- comment、keyword、`0x2A`、`'\x21'`、`!`、`!=`を含むstreaming lexer
- block scopeとshadowingを扱うsymbol table
- 定数設定や破壊的transferを出力するBF codegen
- `if`、`else`、`while`、`!`、比較を含む第4段階direct parser
- arena page/bank境界、full AST、前方callの名前解決、Continuation IR、ABI出力
- local配列の連続slot配置、定数式添字の畳み込み、宣言ごとのゼロ初期化
- static global layout、宣言順initializer、local/global配列の動的添字
- 配列の値渡しとsnapshot、全体代入、activation固有outboxによるaggregate return
- enum/struct、多次元配列、nominal型検査、field/index projection
- 文字列escape、`cell[]`長さ推論、`len`の非評価、`const cell`と定数名の配列長
- 16-bit logical offsetの構築、aggregate elementと多次元の動的projection portal
- method call糖衣、definition/call-site名前衛生を持つblock macro、program全体の`abort`

内部testの追加時は任意の`*_test.bfc`へtest関数を定義し、`tests/test.bfc`の`main`から明示的に
呼び出す。

## 対応する入力

`LANGUAGE.md`の初期実装第1〜12段階から、次を受理する。

- ちょうど1つの`void main()`とscalar/array/void function定義
- scalar/array parameter、前方call、直接・相互再帰、scalar/aggregate `return`
- nested block、空文、scalar `cell`宣言
- scalar/aggregate globalと、宣言順に実行するinitializer
- payloadなし`enum`、nominal `struct`、任意要素型・多次元の固定長配列
- enumの`Type::Variant`、struct fieldの`.`、定数添字の多段projection
- 型が一致するaggregate initializer、全体代入、値渡し、値返し
- selfhost frontend専用の`Type { field: expression, ... }`（省略fieldは0、記述順評価）
- local/globalのaggregate要素と多次元配列に対する動的な多段projection
- 文字列リテラル、直接文字列initializerによる`cell[]`長さ推論、compile-time `len`
- file-scopeの`const cell`、forward定数参照、定数名を使う配列長
- receiverを第1引数にするmethod call糖衣
- file-scope block macro、nested macro、expression/place parameter、fresh localとdefinition-site free name
- 展開先functionからのmacro `return`と、任意のactivationから即時停止する`abort()`
- 10進・16進整数リテラルと文字リテラル
- `input()`、`output`、literal専用の`output_str`、`=`、`+=`、`-=`
- 単項および二項の`+`、`-`
- 単項`!`、`==`、`!=`、`<`、`<=`、`>`、`>=`
- 短絡評価する`&&`と`||`
- 型の論理cell数`sizeof(Type)`・直接fieldの位置`offsetof(Type, field)`（結果0〜255、selfhost frontendのみ）
- `if`、`else`、`while`
- ASCII空白、行コメント、blockコメント

struct literalは既存のSet／Copyとaggregate loweringへ落とし、公開CIRの形式は変更しない。
Rust frontendは未対応のため、compiler本体の実装にはこの構文を使わず、従来どおり
Rustの`--run-ir`からbootstrapできる状態を保つ。新構文を使った入力はselfhostから
BFまたは公開CIRへコンパイルする。

```sh
python3 scripts/verify-selfhost-struct-literals.py \
  --compiler target/release/bfc --interpreter target/release/bf-interpreter \
  --selfhost-compiler tmp/compiler-profile.bf --cir-compiler tmp/compiler-cir.bf
```

`sizeof`／`offsetof`も既存の定数Set等へ落とすため、公開CIRの形式は変更しない。
型指定専用で、`sizeof(cell[256])`等の256以上の結果はコンパイルエラーになる。
詳細は[言語仕様](../../LANGUAGE.md#sizeofoffsetofselfhost-frontend)を参照。
Rust frontendでは未対応のため、bootstrap対象のcompiler sourceには使用しない。

```sh
python3 scripts/verify-selfhost-layout-queries.py \
  --compiler target/release/bfc --interpreter target/release/bf-interpreter \
  --selfhost-compiler tmp/compiler-profile.bf --cir-compiler tmp/compiler-cir.bf
```

production経路には、identifier 64 byte、block nesting 16段、uniform
frameのlocal/temporary/outbox合計239 cell、localは16-bit・large globalは24-bit dynamic offset、packed AST/IR arena
2,097,152 cell（先頭1 cellはnull用）という明示的な制限がある。型layout、struct field offset、static globalのbase/sizeは
little-endian 24-bit値で保持し、配列長256と`cell[255][256]`のようなlarge globalを受理する。
streaming parserは、function bodyの
local宣言を開始するnominal型定義がそのfunctionより前に現れることを要求する。
制限超過または後段階の構文を検出すると`BFC_STAGE12_ERROR`を出力して停止する。runtime演算は
通常のBFCと同じくmod 256でwrapする。動的projectionは2 byte（large globalは3 byte）のlogical offsetを
左から右へ各indexを1回ずつ評価して構築する。非placeのaggregate式への動的projectionは、
frameへmaterializeできる239 cell以下の値だけに対応する。旧第4段階direct parserは内部回帰test用に
残している。

エラーは内部codeに続けて原因を表示する。例えば次の入力では、足りない`;`の次のtokenを指す。

```text
BFC_STAGE12_ERROR:AZ
input:3:2: error: unexpected token
expected ; but found identifier 'output'
```

lexer/parserの位置は1始まりの行とbyte列（tabも1byte）で、CRLFは一つの改行として数える。
24bitの位置counterを使い、表現範囲を超えた場合は位置を省く。入力はstdinなのでファイル名は`input`と表示する。
意味解析では未知の変数・関数・型・fieldなどの名前と、解析中の関数を表示する。
ASTに位置を保存していないため、解析後のエラーにEOFの行・列を表示することはしない。
macro/CIR lowering/BF生成の内部エラーにもphaseまたは内部codeを残す。

診断も標準出力へ書く。圧縮entryでは先頭の`@BFCRLE2;`に続いて表示され、
生成中のエラーでは既出のBFに続くことがある。`BFC_STAGE12_ERROR`を含む出力は生成物として扱わない。
内部codeと既存のmarkerによるエラー検出は維持する。
例えば`AA`の場所は`rg -n "'A', 'A'" selfhost/stage2/compiler`で検索できる。
`fail`／`fail_named!`／`fail_lexical!`のIDは、行の移動やcallの追加で振り直さない。
診断文は`01_diagnostics.bfc`の`diagnostic_message`へまとめる。
位置の更新も`diagnostic_advance`関数で共有し、読込箇所ごとのカウンタ分岐の展開を避ける。
新しい箇所には未使用の組を使う（`AA`〜`ZZ`の676通り）。削除したIDも過去のログのために
再利用しない。初回は`AA`〜`IA`の209組を使用した。`EF`・`EG`・`GX`は処理削除に伴い廃止し、
`IB`は256倍の24-bit overflow、`IC`はdispatch ID overflow、`ID`は戻り値サイズ超過に使用する。
次の追加は`IE`から始める。
`scripts/verify-selfhost-diagnostics.py`で不正入力の診断とnative/RLE-onlyの一致を検証できる。

Continuationにはarena上の`NodeId`とは別に1始まりの密な16-bit dispatch IDを割り当てる。
既定bit-PCは必要幅内でIDのbit順を反転してbinary treeで選択する。
互換byte-PCではBF出力前に、継続数`N > 256`ならpage幅を`ceil(sqrt(N + 1))`へ均衡化し、
dispatch IDをpage/slotへ再符号化する。0は予約し、IDの昇順と関数境界は維持する。
profile headerも再符号化後のIDを使うため、異なる版のprofileは関数名で比較する。
CIR出力はこのBF専用の再符号化を行わない。
通常・compressed・profileのBF出力では、call、return/abort、動的projection、短絡論理、
aggregate materializationを含まないif/whileを同じcontinuation内のBF loopとして保持し、
dispatcherへの往復を省く。条件とelse flagのtemporaryをbodyから予約し、239-cell上限へ
収まらない場合は従来のcontinuationへ戻す。公開CIR出力でもversion 2のlocal loop命令として
保持し、Rust adapterが`FrameInstruction::Loop`へ変換する。従来のversion 1も読み込み可能。
以下のcountdown規約は`--disable-bit-dispatch`で選ぶ互換byte-PCに適用する。
byte backendはhigh byteのpage選択とpage内low byteの両方を破壊的countdownでdispatchし、
caseごとのPC copy/restoreと定数比較を行わない。call先のPCは移動先contextの`NextPc`へ設定し、
dispatch cycle末までは`Pc`を0に保つ。
dispatcherとarray portalのcountdownでは段の間に原点への往復を挟まず、`[-[-...`を生成する。
これによりrepository interpreterのCountdown最適化が適用される。選択後のcaseから戻るときも、
追跡済みのpointer位置から次のguardへ直接移動する。

### 整数幅とABIの制限

関数数の255個制限と未使用の1-byte関数番号は撤去した。関数参照は24-bit `NodeId`で保持し、
BFでは16-bit continuation ID、CIRでは別途採番する16-bit関数IDへ変換する。
`main`の引数検査は引数listが空かを直接調べ、件数のbyte wrapには依存しない。

| 対象 | 現在の表現・残す制限 |
| --- | --- |
| BF frame | 既定bit-PCはhead＋saved resume bits＋zero＋local/temporary/outbox。左stackの幅は最小96、最大255 cell。互換byte-PCの管理領域は16 cell |
| BF dispatch ID | 1〜65,535。0は予約し、overflowを拒否する |
| global base・型サイズ・field offset | 24 bit。加算・乗算のoverflowを拒否する |
| 動的projection | localは16 bit。globalは必要な場合だけ24 bit。global全体サイズ・物理配置も24 bitへ収まる必要がある |
| local・引数・aggregate return | frameにmaterializeするためbyteサイズ。戻り値の上位byte切り捨てを禁止 |
| lexer・scope・macro | identifier 64 byte、配列次元/semantic scope/macro展開16段、macro scope32段、展開中のmacro引数64個。固定長bufferに対応するチェックを維持 |

stage2のBF backendはRust側のD=16 chunk ABIとは別方式であり、D=8/D=16切替は持たない。
headerのfield順序とアドレス式は[ABI-selfhost.md](../../ABI-selfhost.md)を参照。
`FRAME_DATA_BASE = 16`は管理領域の幅で、frame全体を16 cellに固定する指定ではない。
`--unlimited-tape`はこれらstage2内の表現幅や固定長bufferを拡張しない。
現方式のframe/offset上限を広げるには、チェックの削除だけでなくIRとcodegenの表現変更が必要になる。

256 cell以上のglobal動的アクセスは、BF backendで共有portal accessorへの要求とresumeへ分割する。
load/store/add/subtractの4継続をID空間の先頭に予約してから、user継続・resumeを含めてpage幅を均衡化する。
resumeは元の継続の直後に置くため、既存の関数entryとprofileの関数範囲を維持する。
profile上の`portal0` / `portal1` / `portal2` / `portal3`は、この4種類の共有アクセサである。

portalが必要なprogramのglobal領域は、論理256 cellごとに16 cellの管理領域を前置する。
論理アドレス・型layout・CIRは変更せず、BFの定数globalアクセスも同じ物理配置へ変換する。
最終pageのpaddingを除く追加領域は6.25%。function frameとzero anchorの契約は従来どおり。
要求はbase pageの管理領域へ移し、dispatcherのcontextをそのpageへ切り替える。
アクセサはpage番号をnibble分解し、16 page単位と1 page単位で要求packetを搬送する。
選択page内の256 case countdownは操作ごとに一度だけ出力し、全要素を列挙しない。
終了時はbase pageへ戻り、site固有のresumeが値をcaller frameへ回収する。
配列先頭がpage境界とずれている場合のcarry、部分page、範囲外loadのzero/writeの無操作も扱う。
この間user functionを実行しないため、page管理領域は非再入の一時領域として共有できる。
255 cell以下とlocal配列には従来のinline countdownを使う。

境界・再帰・隣接globalとのalias・配列長に依存しない出力サイズは次で検証できる。

```sh
python3 scripts/verify-selfhost-portals.py \
  --compiler target/release/bfc --interpreter target/release/bf-interpreter
```

最終BF出力はbufferを持たず、その場で通常BFまたはBFCRLEへ書く。
`compressed` entryは反復命令の回数だけを短縮し、命令間の統合・相殺やloopの書換えはしない。
定数生成時の短い加減算の選択は維持する。full16での出力最適化の実行費用を受け、
16 tokenのpeephole最適化器は撤去した。経緯は
[`BF_OPTIMIZATION_NOTES.md`](../../BF_OPTIMIZATION_NOTES.md#stage2のstreaming-bf最適化)を参照。

arena recordは`next`と頻出fieldを前方へ置いた4〜20 cellのkind別layoutを使用する。
Continuation、global、wide addressを保持するname/index/field expressionは20 cellである。
literal、input、unary、binary、
`len`の結果型は`cell`から自明なのでhandleを保存しない。その他のexpressionはsemantic解決後に
source名fieldを型handleとして再利用する。これにより型情報専用fieldを増やさず、profileした
node領域を30.5%削減する。scalar literalは値を短いrecord内へ詰め、parse時に連続して確保された
右辺literalはbinary recordの未使用fieldへ即値として埋め込む。両辺literalのbinary式とliteralへの
unary式はその場で畳み込み、不要になった末尾recordをarenaへ戻す。

continuation形式の`if`では、生きている片側の終端や空の終端を合流先に再利用する。
`while`では直前のブロックが空の場合だけ条件評価の入口へ再利用し、backedgeで
直前の命令を繰り返さない。不要なGotoとcontinuationは構築時に省き、既存のtailを復元して
後続命令をappendする。全CIRの辺の張り替えや命令の複製は追加しない。
BF出力と公開CIR出力の両方で同じ規則を使う。

static globalsの右にzero anchorを置き、各activationの`Active`をallocation flagとして保存する。
global accessはcurrent frameからanchorへ左走査し、処理後にanchorからfrontierへ右走査して同じ
activationへ戻るため、再帰深度によらず単一のstatic領域を参照する。動的添字はsource indexを
一度だけframe temporaryへ評価し、local/global共通の破壊的countdown portalで対象要素を選択する。
配列引数は後続引数の評価前にcaller temporaryへ完全にsnapshotする。配列returnは全functionで
必要な最大長を予約したcaller固有outboxへ渡し、resume continuationが直ちに所有temporaryへ回収する。
BF backendではscalar・aggregateの引数snapshotをcalleeへ破壊的に搬送する。
各引数は独立したtemporaryへ評価済みで、resumeでは再利用できるためsourceの復元は不要。
returnもlocal payloadをcallerのValue／outboxへ直接消費し、FRAME_VALUEへの中継copyを省く。
resumeはValue／outboxを一度だけ読み、所有temporaryへmoveする。
空きframeは初回tapeとreturn後の全域cleanupによって0なので、call前の全域clearは省く。
portalとanchor scanは空きframeを書き換えない。戻りPCの配送とreturnの全域cleanupは維持する。
callee headerの定数設定とcaller Value／outboxへの配送も、既知zeroへ加算する。
公開CIRの形式・命令は変更しない。
returnのloweringは静的localの名前・field・indexを直接payloadへ渡し、返値temporaryを省く。
globalや動的アクセス、計算式は従来どおりmaterializeする。BFと公開CIRで共通の変換。

動的offsetのloweringは、low byteがまだ0であることをprojection間で引き継ぐ。
256の倍数のstrideはその事実を保ち、stride 1のbyte indexはcarryなしの`IR_ADD`へ落とす。
途中にlowへの非ゼロ寄与があれば従来のcarry処理を使う。BFと公開CIRで共通の変換で、既定ON。
BFの大小比較は既存scratch 11〜14でSLIDEを使い、operandを一度だけ消費する。
二つの出口をzeroセルへ位置合わせして結果を返し、scratchを0へ戻す。frame幅の追加はない。
`>`／`<=`はoperandを逆順に渡して同じ格納先へ結果を返し、比較前のswapを省く。
nibble有効時のcounterは4 bit左右のzero guardでbounded SLIDEを使う。
frameではportal entry/resumeで死んだBranchも利用し、static scratchだけ7セル予約する。
通常設定のframe幅と生成BF、公開CIRには影響しない。

## 検証

repository rootで次を実行する。

```console
scripts/verify-stage2-selfhost.sh
python3 scripts/verify-selfhost-compressed.py --compiler target/release/bfc \
  --interpreter target/release/bf-interpreter
python3 scripts/verify-stage2-limits.py --compiler target/release/bfc \
  --interpreter target/release/bf-interpreter
python3 scripts/verify-selfhost-local-control.py --compiler target/release/bfc \
  --interpreter target/release/bf-interpreter
python3 scripts/verify-selfhost-offsets.py --compiler target/release/bfc \
  --interpreter target/release/bf-interpreter
python3 scripts/verify-selfhost-comparisons.py --compiler target/release/bfc \
  --interpreter target/release/bf-interpreter
python3 scripts/verify-selfhost-call-moves.py --compiler target/release/bfc \
  --interpreter target/release/bf-interpreter
```

`verify-stage2-limits.py`は301関数の小さな入力を通常BF・圧縮BF・CIR経路でコンパイルして実行し、
255/256境界のcall/return、サイズ切り捨て拒否、arena・算術境界を検証する。自己入力実験は行わない。
`verify-selfhost-local-control.py`は入れ子の分岐・loop、inputを含む条件、従来経路へのfallback、
temporary上限付近をBF製compilerとIR VMで照合し、RLE-only/全ONの意味・論理counter一致と
公開CIR経路を検証する。
片側・両側return、空のthen/else、else-ifの合流、命令のある/ないwhile入口も検証する。
`verify-selfhost-offsets.py`は全byte index、全page、入れ子・field offset・local配列・
index評価中のcallとcarry fallbackをBF／公開CIR／RLE-onlyで照合する。
`--enable-nibble-transfer`でselfhost nibbleとの併用、`--selfhost-compiler PATH`で
生成済みstage2 BFとIR VMのbyte一致も確認できる。
`verify-selfhost-comparisons.py`は全65,536 pairの四つの大小比較、元operand保存、
dirty scratchと離れたoperand、同一operandを検証する。RLE-onlyでは境界pairを確認する。
`verify-selfhost-call-moves.py`は全byte値で重複引数、後続引数によるglobal変更、
入れ子call・深さ255までの相互再帰とframe再利用、scalar／struct／32セル配列return、
globalと元localの保存を検証する。
BF／公開CIR／RLE-only端点を照合し、`--enable-nibble-transfer`と
`--selfhost-compiler PATH`にも対応する。

identifierのinternは、`(length + 最後の文字) modulo 128`でbucketを選び、
lengthと全文字の照合で同じspellingかを判定する。連番の名前も分散させ、
bank/page/slotの3個のcell[128]と9セルのNAME_RECORDを使う。
文字列の走査は残り文字数を減算し、arenaカーソルをその場で更新する。
内部testで長さ1〜64、suffixの衝突、byte wrap、arena末端、resetとhygieneを検証する。

parserの型名探索は名前付き型だけのリストを辿る。named TYPEの未使用C fieldを
リンクに使い、NEXTによる全型リストとarray TYPEのC fieldのlengthは維持する。
未解決の前方参照も登録し、reset_ast_arenaで両リストを初期化する。

file-scopeの名前解決は、parse完了後にNAME_RECORDのNEXT/TAGを宣言索引へ
切り替える。macroがあれば展開前、それ以外はsemantic解析の開始時に構築する。
macro lookupと正常な宣言衝突検査にも索引を使い、semantic解析で共有する。
名前recordは9セルのまま、同種宣言の最初のpointerを保持し、異種の衝突は
従来の検査へ戻して診断順を維持する。reset_ast_arenaでparse用の状態へ戻すため、
索引を作った後は次のresetまでidentifierをinternしない。local scopeの逆順探索は維持する。
globalのtagにはscalar／small aggregate／large aggregate／64セルbufferの配置分類を
記録する。配置走査のたびに型・幅を読み直さず、初期化時は非scalarをaggregateとして扱う。

`output`は静的local、field、定数添字のcellを直接読む。出力は値を壊さないため、
temporaryへの保存copyは作らない。即値、const名、`len`は内部の`IR_OUTPUT_CONSTANT`へ落とす。
BFでは命令境界でゼロの`FRAME_RESTORE`へ定数を加え、出力後に同じ値を引いて戻す。
既知値のresetはRLEの加減算1命令で済み、clear loopや出力専用cellを増やさない。
公開CIRは従来のtemporaryへのSetとOutputに展開してslot番号も維持する。
global、動的添字、callなどの式は従来どおり一度評価してから出力する。

`output_str("text")`は最初のNULまでを出力するliteral専用文。NULがなければ全byte、
空literalなら出力なし。macro経由のliteralも受理し、配列変数は現時点で受理しない。
内部の`IR_OUTPUT_STRING`はliteralのbyte列を保持し、BFでは既存zero scratchを
文字間の差分で更新して`.`を出し、最後に既知値を引いてゼロへ戻す。
literal幅のframe確保やaggregate引数copyは不要。公開CIRは既存のSet／Outputへ展開する。
compilerの固定文字列は`compiler_output_str!`で出力し、test harnessは同じbyte列をcaptureする。

生成済みstage2 BFを使う名前解決の回帰検証は次で実行できる。

```console
python3 scripts/verify-selfhost-name-index.py --compiler target/release/bfc \
  --interpreter target/release/bf-interpreter --selfhost-compiler PATH
```

25通りの宣言名衝突、複合エラーの診断順、前方参照、shadowing、scope rollback、
macro hygieneとdefinition-siteの名前、BF／公開CIRを確認する。
`--reference-compiler PATH`で旧stage2 BFの全出力とも照合できる。

診断だけの短い回帰検証は次で実行する。全call siteのID重複・引数漏れと、lexer・semantic・
内部算術helperのエラー表示および停止を確認する。compiler自身を入力する実験は行わない。

```console
python3 scripts/verify-stage2-fail-sites.py --compiler target/release/bfc \
  --interpreter target/release/bf-interpreter
```

巨大なbootstrap BFを生成・実行する前に、同じBFC製compilerをContinuation IR上で直接動かせる。
出力は逐次書き出され、進捗とmemory指標は標準エラーへ出る。

```console
scripts/concat-stage2-compiler.sh main > stage2-compiler.bfc
bfc --run-ir --ir-progress-interval 1s stage2-compiler.bfc \
  < stage2-compiler.bfc > stage2-self.bf 2> stage2-self.metrics
```

この経路はfrontend/loweringとselfhost compiler本体の高速な診断用である。生成したcompilerを
Brainfuck VM上で動かす回帰は、引き続き`verify-stage2-selfhost.sh`で確認する。

production selfhostでは、selfhost frontendがcompact binary CIRを出力し、Rust ABI backendへ
渡せる。`cir` entryだけがserializerを含み、targetの`main` entryには含めない。
この経路の最終BFは[ABI-rust.md](../../ABI-rust.md)の配置になる。selfhostのlogical storageを
adapterで変換してからRust backendで配置し直すため、selfhost BFの物理配置は引き継がない。

```console
scripts/concat-stage2-compiler.sh cir > stage2-cir-compiler.bfc
scripts/concat-stage2-compiler.sh main > stage2-compiler.bfc
bfc --run-ir --ir-progress-interval 15s stage2-cir-compiler.bfc \
  < stage2-compiler.bfc > stage2-compiler.cir 2> stage2-cir.metrics
bfc --cir-input stage2-compiler.cir --unlimited-tape \
  > stage2-compiler.bf 2> stage2-backend.metrics
```

`--cir-input -`でstdinからも読める。decoderはmagic/version、24-bit範囲、frame/global境界、
call layout、CFG所有関係を検証する。backendの最終BF文字列化はrun-length BF IRからstdoutへ
直接streamingし、出力サイズ分の`String`を確保しない。

CIRからprofile mapつきBFを生成し、進捗・memoryを監視しながらfull self-hostをsamplingする手順は
[`BF_OPTIMIZATION_NOTES.md`](../../BF_OPTIMIZATION_NOTES.md#長時間self-host-profileのrunbook)にまとめている。
長時間計測ではBFと同時に`--profile-map-output`を指定し、同じartifact専用のsidecarを保存する。

検証scriptは最初に`test.bfc`版をBFへ変換して内部testの`ok`を確認する。続いて`main.bfc`版を
連結して二段階のコンパイルを実行する。生成結果にエラーmarkerやBrainfuck以外のbyteがないことを
調べた後、第7段階のglobal/portal回帰に加え、配列initializer、全体代入、値渡し、再帰的aggregate
return、引数snapshot、enum/struct、多次元配列、定数/動的field/index projection、文字列、`len`、
`const cell`、method、macro、`abort`を含む生成programを
実行し、期待するbinary出力と比較する。配列のscalar利用、長さの型不一致、定数範囲外アクセス、
enumのzero variant欠落、再帰struct layout、定数循環、不正な配列長推論、macro循環も拒否を確認する。
さらに旧4,096-cell arenaを超える400 statementの入力をコンパイルし、拡張容量を回帰検証する。

## セルフホスト時のテープ容量

通常targetとの互換性確認には30,000 cellを使う。ただし、full AST arenaを含むcompiler
artifactは`bfc --unlimited-tape`で生成し、`bf-interpreter --unlimited-tape`で実行する。
完全なセルフホストcompilerの
開発・bootstrap・検証で不足する場合は、BF interpreterとcompiler backendのテープ上限を
動的拡張または実質無制限にしてよい。30,000 cellへ収めるためだけに言語機能を大幅に削ったり、
compilerを過度にmemory tuningしたりすることは目標にしない。セルフホスト経路が成立した後、
必要なら別途profileを取り、有限target向けの現実的な構成を検討する。

現行flagはstatic layoutとinterpreterの実行時上限を外すが、個々のfunction frameを作る
`FrameLayout`には30,000-cell上限が残る。現在のcompiler frameはこの範囲内であり、大きなglobal arenaを
static regionへ置くためにこのflagを使用している。

第13段階の初期arenaは64 page、16,384 logical cellだった。第13段階の自己入力計測では、固定13-cell
recordが12,567 byteでarenaを使い切ったのに対し、kind別compact recordは15,454 byteまで到達し、
同じ容量で22.97%改善した。旧direct parser専用sourceをproduction連結から除外すると、この構成の
到達位置は15,431 byte、production sourceは165,134 byte、Rust-bootstrap BFは約199 MBになった。
さらに4-cell literal、binary右辺即値、parse時定数畳み込みを導入すると、169,294-byteのproduction
sourceに対して17,726 byteまで到達し、直前構成から14.87%改善した。現在の密度で全sourceへ単純外挿
すると約156,000 cellであり、16-bit handleの65,536-cell上限を超える。

このため現在は`cell[255][256]`を16 bank置き、NodeIdをbank/page/slotの3 cellへ拡張して
1,044,480 logical cellを確保する。bankはarena access helperだけで選択し、Continuationのdispatch IDは
従来どおり独立した16-bit page/slot値を使う。参照fieldが1 cell増えるためrecordも拡大するが、
自己入力の旧密度から見積もった必要量には余裕がある。代償として内部test用のRust-bootstrap BFは
約1.76 GBになる。開発用interpreterはprofileなしの実行時にraw命令配列を作らずFast IRへ直接RLE変換し、
pointer source offsetも連続rangeへ圧縮する。これにより同artifactの内部testは最大RSS約2.56 GBで
実行できる。その後、型・struct offset・global base/sizeを24-bit化し、階層portalで
`cell[255][256]`の最終要素を読み書きする回帰まで通した。

旧経路の自己コンパイル上の制限は、full ASTと生成中Continuation IRを同じarenaへ同居させる空間量だった。
4 bank（261,120 cell）と8 bank（522,240 cell）はIR lowering中に枯渇した。測定用の16 bank
（1,044,480 cell）ではloweringを越えてBF出力へ入ったが、335秒で5.34 GBを出力しても未完であり、
bank追加だけでは最終解にならなかった。

binary CIR経路では184,330-byteのproduction sourceを約248秒、最大RSS約89 MiBで自己入力し、
245 function、5,737 continuationを含む145,210-byteのCIRを出力できた。Rust側はflat frameを
aliasを保つ単一aggregateへ写し、16-bit local offset portalと24-bit global baseを既存ABIへ接続する。
global dynamic regionはsegment化し、scalar globalをanchor近傍へ置き、遠距離portal requestは
regionごとのhidden routerで共有する。測定時の917MB BFは約2.5秒、最大RSS約131 MiBでstreaming
出力できた。最初の素朴な接続は8.42GB、75秒、最大RSS約8.36GBだったため、出力を89.1%、backend
時間を96.7%、peak memoryを98.4%削減した。artifact自体はまだ大きく、routerから各segmentへの
request packet搬送とdispatcher縮約が次のcode-size改善点である。

`python3 scripts/verify-selfhost-arena-advance.py --compiler target/release/bfc --interpreter target/release/bf-interpreter`でarena_advanceの全byte pair、bank/page carry、overflow、公開CIR経路の回帰検証を実行できる。local initializerの先行clearは省略し、初期化なしlocalは毎回zeroに戻す。

静的localへの単純代入はRHSを直接destinationへloweringする。callは引数をsnapshotしてから返値を受け取り、一般式と重なるrangeは中継snapshotを維持する。局所if/whileは非zero条件を直接使い、body入口で所有conditionを消す。公開CIRも同じ意味で出力する。

計算されたaggregateのfield/indexを取り出す場合は、private base temporaryの選択cellをMoveで消費してから領域を解放する。静的user localの値は保存し、公開CIRは既存Set＋Addで表現する。`verify-selfhost-call-moves.py`は入れ子のprojectionとtemporary再利用も検証する。
arena_read/writeはprivate NodeId parameterに直接field offsetを加算し、arena_advanceのcall／返値搬送を省く。3関数のcarry・overflow処理はplace macro `arena_advance_in_place!`で共通化する。offsetには更新先とaliasしない安定した値を渡す。`verify-selfhost-arena-advance.py`が3関数の全byte pairとread/write先・caller保存を照合し、bank選択とportal本体は共有する。


## 24-bit global配列の試作

`experiment/global-array-24bit`では`cell[2][256][256]`のようなlarge globalを動的に
読み書きできる。添字のbank/page/slotは各1cellで、bank→page→slotのselectorを共有する。
scalarのread/store/add/subtractと3cellのload/storeに対応する。通常local frameは増やさず、
wide portalがあるprogramではpage headerを128cell（3cell buffer込み131cell）にする。

arenaは`cell[32][256][256] arena_cells`一つにまとめ、bank別分岐を除いた。
現時点では性能改善としての採用ではない。自己入力bit+nibbleのRLE増加を含む結果は
[評価記録](../../optimize_logs/SELFHOST_WIDE_GLOBAL_ARRAY_EVALUATION_20261020.md)を参照。

Rust backend/IRは最大`cell[256][256][256]`まで扱うが、selfhostのsize・物理位置は
24-bitのままなので2^24 cellそのものは表せない。単なるrankの制限ではない。
公開CIRはwide命令がある場合にversion 3を出し、従来の入力はversion 2のまま。
version 3のoffsetは3byte、長さとbaseも3byteで、3cell load/storeを一要求として保持する。
