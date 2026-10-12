# bf-compiler のコード構成

BFCソースと外部バイナリCIRを受け取り、Brainfuckへコンパイルする。
開発用に、Continuation IRを直接実行するVMも含む。

## 探す場所

| ディレクトリ | 責務・入口 |
|---|---|
| [src/frontend/](src/frontend/mod.rs) | BFCソースの字句解析、構文解析、マクロ展開、型検査。`lower_source` / `lower_sources` が入口。 |
| [src/frontend/lowering/](src/frontend/lowering/mod.rs) | 型付きHIRから仮想スロットを持つContinuation IRへの変換。 |
| [src/cir/](src/cir/mod.rs) | Continuation IRの定義・検証、共通解析、インライン化、制御フロー整理、記憶領域の割り当て。 |
| [src/cir/input/](src/cir/input/mod.rs) | 外部バイナリCIRの形式と検証、内部Continuation IRへの変換。 |
| [src/cir/vm/](src/cir/vm/mod.rs) | IRの直接実行。実行統計・phase集計は `metrics.rs`。CLIの `--run-ir` に対応。 |
| [src/backend/](src/backend/mod.rs) | フレームとグローバル領域の物理配置、BF出力計画。 |
| [src/backend/codegen/](src/backend/codegen/mod.rs) | dispatch、call/return、動的配列アクセス、値搬送などのBF生成。 |
| [src/bf/](src/bf/mod.rs) | BF命令、出自情報、局所最適化、通常・圧縮形式の出力。 |
| [src/cell/](src/cell/mod.rs) | 静的セル番号を使う独立した低水準API。`compile(&Program)` / `lower(&Program)` が入口。 |
| [src/cli/](src/cli/mod.rs) | `bfc` の引数処理、入力読み込み、コンパイル・実行、計測ファイルの入出力。 |

[src/lib.rs](src/lib.rs) が公開APIを再公開し、[src/main.rs](src/main.rs) がCLIを起動する。
モジュールの階層は内部構成であり、利用側は従来どおり `bf_compiler::lower_source` などを使う。

BF生成は `backend/codegen/mod.rs` を入口に、`portal_plan.rs`（portal計画）、
`dispatch.rs`（実行ブロック選択）、`selection.rs`（破壊的な選択BFの骨格）、
`instructions.rs`（命令と局所制御）、
`control.rs`（call/return）、`portal.rs`（動的配列アクセス）、
`transport.rs`（アドレスと値搬送）、`provenance.rs`（出自情報）に分かれる。
各モジュールは同じemitterの状態を使い、pointer位置とcontextの規約を共有する。

`selection.rs`は0/1 bitの破壊的if/else木と、byte/digitをconsumeするcountdownを
別々のhelperとして共有する。ABI field、葉の命令、移動先と原点の付け替え、範囲外の処理、
profileの付与は各呼び出し元が決める。葉が別contextへ移る場合は、古い括弧を閉じる位置に
0のguardが来るように原点を付け替える必要がある。入力表現や選択方式まで統一する設計ではなく、
将来payload等で別の方式を使う際は個別に実装できる。現在のnibble payloadはbit木ではなく、
16段countdownを2桁に適用する。各decrementでdigitを更新する旧分解手順はこのhelperの対象外。

CLIは `cli/mod.rs` が処理順を組み立て、`options.rs`（引数と検証）、
`input.rs`（ソース／CIR読み込み）、`output.rs`（BF・CIR出力）、
`execution.rs`（IR実行と進捗）、`metrics.rs`（計測設定とレポート）、
`identity.rs`（成果物ID）を呼ぶ。入力後の実行・出力処理は両入力経路で共通である。

## 処理の流れ

通常のソース入力は次の順で処理する。

```text
BFCソース
  → lexer → parser / AST → macro_expansion → semantic / HIR
  → frontend::lowering（到達可能な関数を仮想スロットへ変換）
  → cir::inline（既定で有効。仮想領域の整理も行う）
  → cir::pipeline（CFG整理 → 演算融合 → スロット割り当て → 保守的なCFG整理）
  → backend（物理配置・出力計画 → BF生成）
  → bf::optimizer → Brainfuck
```

割り当て前後は同じ `ContinuationProgram` 型を使うが、スロット再利用後に適用できる変換は異なる。
ソース入力全体の処理順は [frontend/pipeline.rs](src/frontend/pipeline.rs) に集約している。
[cir/pipeline.rs](src/cir/pipeline.rs) の `optimize_and_allocate` は、仮想CIRの最適化から
スロット割り当てまでを受け持ち、インライン候補の試行評価からも利用する。
`frontend/lowering/` はHIRから仮想CIRへの変換のみを担当する。

[cir/scaled_offset.rs](src/cir/scaled_offset.rs) は、配列offsetの小さい定数倍を
インライン選択後に最適化する。係数2〜8で初期low byteが分かる場合、lowへの定数倍Transferと
最大8回のcarry閾値比較へ置換する。sourceが0なら処理を飛ばし、最初の閾値未満では後続比較も省く。
公開binary CIRの `OffsetAddScaled` にも適用し、9以上・unknown low・alias・生存scratchは従来経路に戻す。
既定ON。公開CIR形式とABIは維持する。


共通の呼び出しグラフ解析（再帰判定・callee順序）は [cir/analysis/](src/cir/analysis/mod.rs)、
フレーム配置とコスト見積もりは [backend/layout_plan.rs](src/backend/layout_plan.rs) に置く。
インライン化の採否判定とBF生成はこの配置計算を共有し、BF emitter内部には依存しない。

`--cir-input` は [cir/input/format.rs](src/cir/input/format.rs) で外部形式を読み、
[cir/input/lowering.rs](src/cir/input/lowering.rs) で内部IRへ変換する。
外部CIRはselfhost compilerも出力するが、入力元をselfhostに限定しない。
既存の `SelfhostCir*` / `lower_selfhost_cir*` という公開API名とバイナリ形式は維持している。
この入力では既に共有されているフラットな記憶領域の関係を保存するため、ソース入力と同じ
インライン化・スロット再割り当ての経路には通さない。

どちらの入力も、`--run-ir` ではBF生成の代わりに [cir/vm/](src/cir/vm/mod.rs) で実行する。
`cell/` の低水準APIは `Cell IR → cell::codegen → BF IR` という独立した経路である。

## 選択式のBF生成option

nibble・直接比較・Anchor16は既定OFFで、独立に選択できる。bit-PCと固定global contextは既定ONである。
通常/圧縮BFとprofile付き出力に共通である。

| CLI | `AbiCodegenOptions` | 動作 |
|---|---|---|
| `--enable-nibble-transfer` | `nibble_transfer` | global搬送のbyteをnibbleへ分解する。 |
| `--enable-inplace-compare` | `inplace_compare` | 比較に使うFrameSlotにzero/flagを予約し、ABI Scratchへのoperand搬送を省く。 |
| `--enable-anchor-bank` | `anchor_bank` | 16 anchorsを使い、stackのglobal往復を272 cells刻みで走査する。 |
| `--disable-static-frames` / `--enable-static-frames` | `static_frames`（既定true） | globalへアクセスする閉じた非再帰関数群を、関数ごとの固定contextで実行する。無効化すると全関数を動的frameへ戻す。 |
| `--disable-bit-pc` / `--enable-bit-pc` | `bit_pc`（既定true） | PCをコンパイル時に1〜16bitへ符号化し、破壊二分岐でconsumeする。動的frame・static frameの両方に対応。無効化すると従来byte-PCへ戻す。旧`--experimental-bit-pc`は有効化alias。 |

bit-PC版は通常関数の独立ABI contextを持たず、必要幅のresume bits（最大16bit）と
zero 1 cellを確保し、chunkの残りをlocalへ使う。scalar/aggregateの返値は右詰め共通outboxへ置く。
比較・Restore・region selectorは消費済みcurrent PC packetの短命セルを使い、使用後に0へ戻す。
packetのheadと生存中のsaved resume bitsには触れない。portal headerと一時portal ABIは別protocolである。
詳細は[frontier規約](../../ABI-rust.md#rust既定bit-pcのfrontier規約2026-10-12)と
[実装評価](../../optimize_logs/RUST_BIT_PC_FRONTIER_ABI_EVALUATION_20261012.md)を参照。

```sh
cargo run --release -p bf-compiler -- \
  --enable-inplace-compare --enable-anchor-bank --enable-nibble-transfer program.bfc > program.bf
```

公開CIRはflat frameを連続aggregateとして保つため、直接比較は従来方式へ戻す。
Anchor16とnibbleは`--cir-input`でも有効である。固定global contextも両入力経路で既定有効で、Anchor16と併用できる。
これらのoptionはCIR出力・inline判断を変更せず、BFを生成する際だけ使う。
論理RLE op数の削減を目的とし、全最適化ONのinterpreterの実時間では遅くなる場合もある。
配置とfallbackの詳細は[Rust ABI](../../ABI-rust.md#選択式の直接比較とanchor16)を参照。

通常の動的global portalは、accessor PCをglobal側で設定し、siteの復帰PCをcaller frameに
保持する。共有accessorの局所選択表でcallerへ戻るため、4 PC byteのcross-stack搬送を省く。
公開CIR入力にも同じbackendを適用する。固定frame・global数/hidden ID容量のfallbackは汎用経路。
byte dispatcherのhigh-byte pageとpage内low byteには連続性を要求し、疎な符号化PC表は内部ABIエラーとする。
疎な表向けの等値scanはない。regionを無効にして論理IDをそのまま使う場合も、この制約が適用される。
詳細と評価は[global portalのPC保持](../../optimize_logs/GLOBAL_PORTAL_PC_EVALUATION_20261007.md)を参照。

固定global contextは到達先に再帰があるcallerを
動的stackに残す。固定context間のcall/returnは定数距離で移動し、calleeの返値をcaller専用resumeで
直接配送する。portal accessorは共有し、関数・global・load/store種別ごとの共有returnが
固定contextのABI Valueまで配送する。site別resumeは局所配送だけを行う。同じ組のleaf requestが
二つ以上なら往路も共有し、単一leafはinlineに残す。siteの復帰PCはcaller内に保持する。
nibble有効時は動的callerとの引数・返値搬送も分解し、liveな引数は元cellへ復元する。
Anchor16は固定領域の後ろに置き、動的stackとの境界だけに適用する。固定contextでも直接比較を使える。
固定portalの既知PCは搬送せず定数設定し、返値分解はcallee近傍のroute scratchを再利用する。
void／aggregate返値のABI Valueはcaller側で直接clearする。
local領域のcleanupはreturn側へまとめ、小さいglobalと共通scratchをanchorの隣に保つ。
固定frameは親子を分離し、同時に生きない兄弟のstorageを共有する。
[生成量の比較](../../optimize_logs/GLOBAL_CONTEXT_SIZE_EVALUATION_20261008.md)と
[配置・共有の評価](../../optimize_logs/GLOBAL_CONTEXT_LAYOUT_EVALUATION_20261008.md)、
[portal共有の評価](../../optimize_logs/GLOBAL_CONTEXT_SHARED_PORTAL_EVALUATION_20261008.md)を参照。
標準テープやhidden ID容量に収まらない場合は、全関数を動的frameとして再生成する。
旧`--experimental-static-frames`は有効化の互換aliasとして残す。
CIR・inline判断・言語仕様は変更しない。nibble等の三option OFFのcompiler入力で従来の動的ABI比
native実行中央値−9.42%、三option ONで−38.81%を確認し、既定ONにした。
[既定化の評価](../../optimize_logs/GLOBAL_CONTEXT_DEFAULT_EVALUATION_20261009.md)、[仕様](../../ABI-rust.md#固定global-context)と
[評価](../../optimize_logs/GLOBAL_CONTEXT_STATIC_FRAMES_EVALUATION_20261008.md)を参照。

既定bit-PCはソース・公開CIR・通常/圧縮BF・profile出力に対応する。
hidden portal entryを含むdispatch先を1から詰めて符号化し、その最大値に必要なbitだけを読み書きする。
一時next PCは16 data cellsとhead一個のchunkを使い、else flagはhead一個を全深さで再利用する。
calleeの最下部には必要幅のresume bits＋zero＋local余白を置き、returnではそのchunkをcallerの次PCとして露出させるため、
動的frameではresume PCの転送は不要。移動後の古い括弧は別の0領域で閉じる。
static frameでは関数ごとにfree PC packetと括弧のzero着地点を予約する。
portalを使う関数には一時portal header／PC packet用の領域も予約する。
return PCは最下部のchunkに保存し、return時にcalleeの次PCへ移す。
既存のcaller別return gateを使い、関数本体のcontinuationは共有する。
portal headerは通常ABIと同じ1 chunkのまま、PCはstack側だけに置く。
要求時にはcallerの消費済みpacketをresume PCとして保持し、一時portal headerを積み、その上の一時PCでaccessorへdispatchする。
globalごと・load/storeごとのaccessorで要求搬送を共有し、nibble optionは動的contextとのoffset・payload搬送に適用する。
固定callerのaccessorは関数ごとに帰路を持ち、globalとの移動・搬送には定数offsetを使う。
同じsource配置を使う固定originの単一cell要求は、共有accessorが元のoffset/store値を直接読み、route中継を省く。
専用phaseはportalへ移動して処理し、返値をstack topへ戻して一時frameを解放する。
保存resume PCをそのまま次のdispatchに使い、caller側のresumeで返値を受け取る。
local accessorは関数・aggregateごとに持つ。移動・返値の帰路だけを領域ごとに持ち、
payload/page resolverはload/store × 256 cells以下/超ごとに共有する。
bit PCとnibble optionの併用時は、動的contextからglobalへ搬送するoffsetを4桁のnibbleのまま保持し、
pageの再分解とpayloadの256段countdownを避ける。payloadは16段×2桁で選択する。
localと固定contextのglobal要求は従来のcountdownを使う。固定contextは定数距離で搬送できるため、
新たにnibble分解する費用が削減分を上回った。
byte/nibbleのresolverを分けて最大8本を共有し、portal headerと一時frameの幅は変えない。
通常bit dispatchが閉じた後の専用phaseで実行し、追加の通常dispatcher訪問は不要。
移動先のheader内の0領域でselectorの括弧を閉じるため、共有groupは各表現ごとに最大128領域。
それを超えるgroupは従来の領域別resolverへ戻す。評価にはPC選択以外の経路変更も含まれる。

```sh
target/release/bfc \
  --compressed-bf program.bfc > program.bf
```

CLIと`AbiCodegenOptions::default()`でbit-PCを使う。selfhost compiler側のABIは変更しない。
[static frame併用の評価](../../optimize_logs/RUST_BIT_PC_STATIC_FRAMES_EVALUATION_20261011.md)を参照。
[Rust bit PCの評価](../../optimize_logs/RUST_BIT_PC_EVALUATION_20261011.md)を参照。

## 実験用の1-cell array portal

既定のfrontier ABIでも、動的アクセスしないlocal struct／arrayにはheaderを置かず、
1-cell AggregateLoad/Storeに不要なsnapshot slotを予約しない。
旧portalを維持したまま自己入力RLEが−20.67%／三option−1.19%となった。
[従来portalとの公平な比較](../../optimize_logs/RUST_LEGACY_PORTAL_COMPACT_EVALUATION_20261013.md)を参照。

`--experimental-array-portal`（APIでは`AbiCodegenOptions::array_portal`）で、
配列ごとのaccessorをread／write／exchangeで共有する試作を選べる。既定OFF、frontier bit-PC専用。
通常のCallで小さいaccessor frameとcallerへの保存resume PCを用意し、
global配列先頭には別のreturn-entry PC、index workspace、request headerを各1 chunk予約する。
local配列はpayloadだけを常設し、アクセス中だけhelperのfree packet windowを作業領域として借りる。
helperを通常Callで確保するため、作業領域は再帰するcallerのactivationへ追加しない。
MODEと省略された引数の0もcalleeへ直接書き、callerに専用のmode／zeroセルを持たせない。
selectorはdispatcherの選択括弧の外で共有し、その内部ではdispatcherを跨がない。

入力は`RESTORE`、返却値は`VALUE`。readは`target → (VALUE, RESTORE)`、
writeは`clear(target)`、exchangeは`target → VALUE`を実行し、最後の`RESTORE → target`を共通にする。
readの入力とwriteの返値は0なので、保存・復元用の第三の値セルは不要。
operationはpage選択後に一度だけREAD／WRITE／EXCHANGEのone-hot flagへ展開し、
payload leafは3つの破壊ifで処理する。page搬送とCall引数は従来のMODE 1セルのまま。
消費済みtargetと未使用VALUEは0なので、最後のtransferで重複clearは行わない。
動的accessorからglobalへnibble搬送するときはpage high／low、payload high／lowの順に
破壊bit treeで選ぶ。固定accessorとlocalはbyte countdownを使い、不要な添字分解を避ける。
global rootのPCはpage移動に同行させず、帰路は2桁のpage番号で戻る。
localではhelperにPCを保持する。複数pageは配列直前と選択pageのallocation headを一時的に0にし、
配列内Scanで往復する。dispatcherを再開する前に元の1へ戻す。

multi-cell Aggregate操作は既存protocolへ戻す。globalでは各pageにも3 metadata chunksを置く。
localで既存経路を併用する配列だけは従来の1 header/pageを残し、scalar resolverと配置を合わせる。
その他のlocal aggregateにはheaderを置かない。callerのliveなABI返値は必要時だけ退避する。
実験フラグだけを理由としたroute chunkの予約も行わず、既存portal／nibble搬送で必要な場合に限る。
公開CIRの出力は変えず、CIR入力にもBF生成時の同じ試作を適用できる。
同じframe削減を入れた従来portal比で、compiler自己入力のRLEは通常設定で＋2.08%、三option併用で＋6.75%。
生成BFは−9.44%／−8.32%だが、RLEでは不利なので既定にはしない。
[初版の構成](../../optimize_logs/RUST_ARRAY_PORTAL_CALL_EVALUATION_20261013.md)と
[frame拡大の修正・再評価](../../optimize_logs/RUST_ARRAY_PORTAL_REGRESSION_EVALUATION_20261013.md)、
[作業領域の一時化](../../optimize_logs/RUST_ARRAY_PORTAL_TRANSIENT_FRAME_EVALUATION_20261013.md)を参照。

## 名前の近い処理

- `cir/structure.rs`: Continuation IRを書き換え、局所的な分岐・ループを構造化する。
- `backend/regions.rs`: IRの意味を保ち、複数ブロックをまとめてBF出力する計画を作る。
- `cir/arithmetic_fusion.rs`: 比較・減算などの演算を融合する。
- `cir/frame_allocation.rs`: 生存期間に応じてスロットやaggregate領域を再利用する。
- `backend/frame_layout.rs` / `static_layout.rs`: フレーム／グローバル領域の物理配置を計算する。
- `backend/codegen/static_frames.rs`: globalへアクセスする閉じた非再帰関数群の固定context配置・call/return。

## テストと設計資料

Rust内部CIRには1-cellの`Terminator::AggregateExchange`がある。16bit offset、入力source、
旧値のdestinationを指定する。入力0はtakeであり、別の命令にはしない。
portalのread/write/exchangeは共通payload helperを使い、bit-PCでは混在する操作の
page/payload selectorも共有する。BFCの言語構文は追加していない。
仕様と測定条件は[Rust ABI](../../ABI-rust.md)と[exchange評価](../../optimize_logs/RUST_PORTAL_EXCHANGE_EVALUATION_20261012.md)を参照。

各モジュール内のユニットテストに加え、[tests/](tests/) に機能別の統合テストがある。

- `tests/language/`: グローバル変数・配列・型・マクロなどの言語仕様。
- `tests/optimizations/`: 比較・減算の融合、局所フレーム、構造化制御などの最適化。
- `tests/cli/`: 出力形式、バックエンドのオプション、計測、入力保護、複数ソース。共通ヘルパーは `support.rs`。
- `tests/public_api.rs`: 公開IRの構築・コンパイル・プロファイルAPI。
- `tests/selfhost.rs`: 明示実行するselfhost全体の互換性検証。

[backend/codegen/tests/](src/backend/codegen/tests/mod.rs) はBF生成の回帰テストを
dispatch、call/return、命令、portal、region出力、インライン化に分けている。
`support.rs` は共通fixtureとVM/BF差分測定、`measurements.rs` は明示実行の成果物出力を担当する。
`cell/continuation_adapter.rs` もテスト専用である。[examples/](examples/) には比較・計測用ドライバがある。

リポジトリルートから通常の検証を実行する。

```sh
TMPDIR="$PWD/tmp" cargo test -p bf-compiler
cargo fmt -p bf-compiler -- --check

# 機能を絞る例
TMPDIR="$PWD/tmp" cargo test -p bf-compiler --test cli
TMPDIR="$PWD/tmp" cargo test -p bf-compiler --test language globals_and_arrays
TMPDIR="$PWD/tmp" cargo test -p bf-compiler --lib backend::codegen::tests::regions
```

明示実行が必要なselfhost全体のテストや測定は、通常のテストではignoredとなる。
詳細は [IR設計](../../IR.md)、[Rust ABI](../../ABI-rust.md)、
[インライン化](../../CIR_INLINE.md)、[領域出力](../../CIR_REGION_EMISSION.md)、
[スロット割り当て](../../FRAME_ALLOCATION.md) を参照。
