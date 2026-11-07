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
  → cir::pipeline（CFG整理 → 小aggregate引数のfield化 → 演算融合 → スロット割り当て → 保守的なCFG整理）
  → backend（物理配置・出力計画 → BF生成）
  → bf::optimizer → Brainfuck
```

割り当て前後は同じ `ContinuationProgram` 型を使うが、スロット再利用後に適用できる変換は異なる。
ソース入力全体の処理順は [frontend/pipeline.rs](src/frontend/pipeline.rs) に集約している。

BF生成後の[zero.rs](src/bf/zero.rs) は、ループ終了で0となるセルを移動後も追跡し、
そのセル上の不要なclear／loopを除く。初期tapeの値はunknownとして扱い、plain／profile付きBFに共通適用する。
loop内へ持ち込む事実は全反復で不変なものに限り、動的なpointer移動後は旧座標の事実を破棄する。
書き換えるcellもback edgeで0へ戻る場合は最大4回の降下解析で証明し、
guardを必ず消費する一回限りのloopでは初回のzero事実を使う。
loopの書込み・guard解析は128ノード以内で打ち切り、未収束時は従来の保守的な判定へ戻す。
別途、ABI生成直後のprogram初期化部分に限り、fresh tapeで不要なclear＋非zero設定を加算だけへ置き換える。
重複書込み後のclearや後段の証明に使う単独zero設定は残す。
zero以外の既知byte値も加算とlinear transferで追跡するが、transferのBF loop自体は保つ。
balanced loopの終了後も、各反復の末尾で再確立され、zero回実行でも成立するzeroは保持する。
入口が既知nonzeroならzero回の可能性はない。これにより転送用scratchの後続clearを省ける。
`BFC_EVAL_BF_ZERO=0`で比較用に無効化できる。

`cir/nonzero.rs`は、local scalarの同じ`Nonzero(x + k)`が構造化Loopの直前とbody末尾にある場合、
`x + k`自体をguardにする。body入口とloop出口でxの値を戻し、条件用copyとBoolean化を省く。
bodyが元のBoolean guardを読む場合は1を設定し、出口では0を保証する。追加slotや寿命解析は不要。
呼出し／portalをまたぐCFGや反転判定は対象外。

通常のdynamic left frontierでは[known_zero.rs](src/backend/codegen/known_zero.rs) が
「fresh frameの引数以外は0」を出発点に、CIRの書込み・合流・back edgeを追跡する。
Return時も0と証明できるscalar／静的fieldはcleanupを省く。コピーを省略して直接返す場合は
実際に出力するbody prefixで証明し、private loweringでbodyが変われば従来cleanupを使う。
fixed／region／uniform、portalの専用mailbox、global／ABI scratchはこの入口仮定の対象外。
frame幅・呼出し規約・公開CIRは変更しない。`BFC_EVAL_ZERO_CLEANUP=0`で比較用に無効化できる。

`--enable-function-inline`（既定ON）が選ぶのは割当前CIRのforwarding inlineで、HIRのinlineではない。
`--enable-generic-function-inline`は以前の汎用CIR複製方式を選ぶ。どちらも`--disable-function-inline`で無効化できる。
backendのregion emissionも既定ONだが、こちらは複数continuationを一度のdispatcher訪問で実行する別機構で、
`--disable-region-emission`で独立に無効化する。一様frame実験ではregion emissionを常に無効化する。

stackの割当単位はAPIの`AbiConfig::new(D)`と`lower_continuations_with_config_and_codegen_options`で比較できる。
Dはdata幅で、head込みの物理幅はD+1。global pageのwire幅16は維持する。既定D16の変更はしていない。
left stack・nibble・直接比較での[16〜256幅の比較](../../optimize_logs/RUST_FRAME_WIDTH_SWEEP_EVALUATION_20261101.md)を参照。

`cir/argument_fields.rs`はinline選択後に1〜16cellのaggregate引数を既存のfield parameterへ分ける。
callerの一時aggregateをscalar replacementとcopy forwardingの対象にし、calleeへ直接搬送する。
値渡しと引数評価順は維持し、0cell・大きい引数・重複parameterは従来表現を使う。
`BFC_EVAL_ARGUMENT_FIELDS=0`で比較用に無効化できる。返値規約と公開binary CIR形式は変更しない。
[cir/pipeline.rs](src/cir/pipeline.rs) の `optimize_and_allocate` は、仮想CIRの最適化から
スロット割り当てまでを受け持ち、インライン候補の試行評価からも利用する。
`frontend/lowering/` はHIRから仮想CIRへの変換のみを担当する。

`FrameInstruction::Nonzero { src, dst, adjustment, true_value, false_value }` は、
`src + adjustment`（8bit wrapping）の非ゼロ判定で定数を選んで`dst`へ書く内部CIR命令である。
`src == dst`でも入力を読んでから結果を書き、異なる場合は入力を保つ。
[cir/nonzero.rs](src/cir/nonzero.rs) がinline選択後・セル割当前に従来のCopy＋Branchをこの意味へ正規化し、
定数transfer畳み込み後にも入力の定数加減算を取り込む。backend入口でも正規化するため、
手組みのCIRと公開binary CIR入力も同じ経路を使う。backendにCopy＋Branchの推測パスはない。
backendはこの命令に対して、隣接guardによる非破壊判定、last-use入力の消費、通常の保存copyを選ぶ。
直後のBranchが真偽値を消費するときは正規化を省けるが、これは明示されたNonzeroのloweringである。
公開binary CIRのBooleanize／Not opcodeとwire形式、selfhost compilerは変更しない。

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
左stack（256KiB予約）と右拡張テープも既定ON。uniform stackは既定OFF。
通常/圧縮BFとprofile付き出力、公開CIR入力に共通である。

| CLI | `AbiCodegenOptions` | 動作 |
|---|---|---|
| `--enable-left-stack` / `--disable-left-stack` | `left_stack`（既定true） | anchorの左へstackを確保する。既定は256KiB予約、`--stack-kib N`で変更。frame payload幅は16のまま。 |
| `--unlimited-tape` / `--limited-tape` | `unlimited_tape`（既定true） | 既定は右拡張テープ。limitedは30,000セルへの配置検査を有効化。小さい左stackプログラムなら例えば`--limited-tape --stack-kib=4`。interpreterにも同名指定がある。 |
| `--enable-global-pool` / `--disable-global-pool` | `shared_global_pool`（既定true） | 左stack＋新版portalでglobal配列を共有compact／heap poolへ配置する。 |
| `--enable-nibble-transfer` | `nibble_transfer` | global搬送のbyteをnibbleへ分解する。動的wide portalの応答は1bitずつ搬送する。動的frontierの定数右辺SubWithBorrowもbit treeで生成する。 |
| `--enable-inplace-compare` | `inplace_compare` | 比較に使うFrameSlotにzero/flagを予約し、ABI Scratchへのoperand搬送を省く。 |
| `--enable-anchor-bank` | `anchor_bank` | 16 anchorsを使い、global往復を16割当単位ずつ走査する。通常D16では272 cells、uniformでは16 activation分。 |
| `--disable-static-frames` / `--enable-static-frames` | `static_frames`（既定true） | globalへアクセスする閉じた非再帰関数群を、関数ごとの固定contextで実行する。無効化すると全関数を動的frameへ戻す。 |
| `--enable-uniform-frames` / `--disable-uniform-frames` | `uniform_frames`（既定false） | 実験用selfhost型の一様activation。幅を全関数の最大local・返値幅から決定し、left stack／bit-PC／共有poolを使用する。static frames・region emissionは無効になる。nibble・直接比較・anchor bank・stack容量指定は併用可能。 |
| `--disable-pool-bounds-checks` / `--enable-pool-bounds-checks` | `pool_bounds_checks`（既定true） | 共有poolへ置くglobal配列の動的slice範囲検査を選択する。OFFでは要求span全体が元の配列内に収まることが前提で、範囲外アクセスは生成BF上のUBとなる。left stack＋global pool／uniform向け。 |
| `--disable-bit-pc` / `--enable-bit-pc` | `bit_pc`（既定true） | PCをコンパイル時に1〜16bitへ符号化し、破壊二分岐でconsumeする。動的frame・static frameの両方に対応。無効化すると従来byte-PCへ戻す。stack方向未指定なら右stackへ戻す。APIでは`left_stack = false`も指定。旧`--experimental-bit-pc`は有効化alias。 |
| `--disable-array-portal` / `--enable-array-portal` | `array_portal`（既定true） | frontier bit-PC上で新版array portalを使う。無効化やbyte-PC選択では従来portalへ戻す。旧`--experimental-array-portal`は有効化alias。 |

`--disable-pool-bounds-checks`はsourceと`--cir-input`の両方で使えるBF生成optionである。
検査ONでは範囲外readが0、writeが無効果となる。OFFではpool化が追加する検査を省く。
CIR VMは引き続き範囲外を診断するため、`--run-ir`とはこのoptionを併用できない。
指定が複数ある場合は最後のenable/disableが優先される。tape指定も最後を使う。
明示的なtape／stack方向指定は`--run-ir`と併用できないが、既定値はIR実行を妨げない。
`compile_continuations`／`lower_continuations`も左stack・拡張テープが既定。
`*_unbounded` APIは互換のため残す。`RunOptions::default()`も拡張テープを使う。
内部の`BFC_EVAL_DIRECT_REGION`等による引数binding試験は旧右stack向け。左stackでは通常のregion emissionを使い、この試験経路には入らない。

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
通常frontier frameの静的local aggregateはresume余白とscalar/outbox領域へ詰め、
1pageのlocal scalar selectorも各caseでfieldの実配置を使う。複数page／legacy bulk portalと
accessor内部bufferは整列を維持する。left stackの小activationでは右詰めoutboxもresume余白へ共有する。
left stackのpooled経路では
nibble scratchをconsume済みPC packetへ置き、専用route chunkを省く。
scalar/outbox末尾の既知zero paddingもreturn時のclear対象に含めない。
直接比較の4セルbankも、通常scalarの後にresume余白が残る場合はそこへ配置する。
PC bits・zero・outboxを保護し、bankをallocation headで分断しない。
frontierでは隣接比較bankの境界zeroだけを共有でき、2bankを7セルへ詰める。
値とflagは独立に保ち、uniformにも同じ共有規則を使う。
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

## 既定array portal

Rust BF backendは新版array portalを既定にする。source入力と公開binary CIR入力の
どちらにも適用し、CIRの公開形式は変更しない。`--disable-array-portal`で従来版へ戻せる。
`--enable-array-portal`と旧`--experimental-array-portal`は有効化alias。
byte-PCや評価用の旧contextでは従来portalを使う。

配列ごとのaccessorはread／write／exchangeを共有する。既定の`local-combined`規約は、
global要求と帰路を局所selectorと共有mailboxで処理し、通常関数のCall/Returnから分離する。
local配列ではアクセス時だけhelperのfree packet windowを借り、
portal作業領域を再帰するcallerのactivationへ常時追加しない。
入力は`RESTORE`、返却値は`VALUE`。readは`target → (VALUE, RESTORE)`、
writeは`clear(target)`、exchangeは`target → VALUE`、最後は共通の`RESTORE → target`。

nibble OFFでは数値添字とcountdown選択を使う。ONではcallerが添字をbitへ分解し、
page/payloadの消費型btreeへ渡す。globalはpage内256cellを連続配置し、localはstackのheadを維持する。
固定globalの2〜64cell aggregateはslideで搬送し、対象外は従来経路を使う。
対応するnibble/static経路では要求packetとaggregate返却の長距離移動列もslideで共有する。
`BFC_EVAL_ARRAY_PACKET_SLIDE=0`でpacket搬送だけ従来形に戻せる。

left stackの共有global poolを使うwide accessorでは、選択先のpayloadは既定でfield別に展開する。
`BFC_EVAL_WIDE_PAYLOAD_SLIDE=1`は2〜8cellのload/storeをmoving loopへ置き換えるサイズ評価用の試作。
消費済みslot bitをmarkerとして借り、page境界で分割するため、header／stackの追加予約はない。
展開BFを減らす一方でloop制御分の実行命令が増える。1cellと9cell以上、local配列の経路は変更しない。

nibble／直接比較／Anchor bankは従来どおり明示有効化。
`BFC_EVAL_GLOBAL_RECORD_ALIGNMENT=power2`の2冪stride試作も既定化していない。
同条件のcompiler自己入力（三option＋power2）では従来portal比で
展開BF−43.12%、論理RLE−13.01%、圧縮BF＋3.54%。小kernelを含め一律に小さくなるわけではない。
[現行ABI](../../ABI-rust.md#既定array-portal2026-10-17)、
[既定化・検証](../../optimize_logs/RUST_ARRAY_PORTAL_DEFAULT_EVALUATION_20261017.md)、
[packet搬送のサイズ・実時間評価](../../optimize_logs/RUST_PORTAL_PACKET_SLIDE_EVALUATION_20261017.md)を参照。
[初版の構成](../../optimize_logs/RUST_ARRAY_PORTAL_CALL_EVALUATION_20261013.md)と
[frame削減時点の比較](../../optimize_logs/RUST_LEGACY_PORTAL_COMPACT_EVALUATION_20261013.md)は過去の評価として残す。

## Continuationごとの実BFを読む

continuation profileには関数名・function ID・continuation ID・代表source spanを含める。
dispatch caseにも入口種別と、既知なら生成関数名を記録する。共有portal等の本文をdispatcherと区別するためである。
次の出力はCIR表示ではなく、最適化後の実BFを切り出したものとなる。

```sh
target/release/bfc --profile-granularity continuation \
  --profile-map-output tmp/program.map.json program.bfc > tmp/program.bf
python3 -B scripts/dump-continuation-bf.py \
  --bf tmp/program.bf --map tmp/program.map.json --output-dir tmp/program-listing
```

`tmp/program-listing/README.md`から関数名・ID・元ファイルと行を検索できる。
各ページのRaw BFリンクは8命令だけの実コードで、カウント付きBFも併記する。
入力は`--compressed-bf`を付けずに生成する。region emission等で離れた断片は別ファイルとし、
元のBF内のbyte範囲を記録する。断片だけを連結して実行する形式ではない。
IDは論理continuation／入口IDであり、内部PCの符号化値とは異なる場合がある。
source位置は代表位置なので、inlineされた命令では関数名と別関数のsource行が対応することもある。
連結sourceを元ファイルへ戻す場合は`--source-map`でbyte範囲のmanifestを渡せる。
同じ調査を繰り返すときは、リポジトリ用スキル
[bf-continuation-listing](../../.agents/skills/bf-continuation-listing/SKILL.md)に再生成手順とsource準備helperがある。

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


## 24-bit global配列の試作

`LogicalOffset`は省略可能な`bank` laneを持つ。large globalは3byte offset、localは従来の
2byte offsetを使う。Rust frontend/IR/backendでは`cell[256][256][256]`の末尾まで扱えるが、
frameや関数引数/返値のaggregate上限は拡張しない。
`codegen/wide_array.rs`がregion・操作・幅ごとのprivate helperを作り、bank/page/slotの選択を
共有する。通常array portalとは別の実験経路で、巨大な距離のBF生成量は今後の評価対象。
公開binary CIR version 3ではwide offsetとspan幅を保持し、version 1/2も引き続き読み込める。
selfhost側のsize/物理位置は24bitなので、2^24 cellそのものの表現には対応していない。
