# BFC Brainfuck ABI — Rust backend

この文書は、Rust製`bf-compiler`のContinuation IR backendが生成するBrainfuckの
内部実行規約と物理配置を定義する。共通する意味とbackendの選び方は[ABI.md](ABI.md)、
BFC製stage2 backendの物理配置は[ABI-selfhost.md](ABI-selfhost.md)を参照。
source入力と`--cir-input`のどちらも、最終的にこのbackendでBFを生成する場合は本仕様に従う。

ABI version 0と、その上に定義するaggregate拡張version 1の設計仕様を引き継ぐ。
旧文書の「セルフホスト拡張」は、セルフホストに必要な言語機能をRust backendへ追加する意味であり、
BFC製backendとの物理ABIの一致を表さない。このversion番号もRust側の設計上の区分である。
現在の`bf-compiler`はversion 1まで実装している。version 0のscalar/array frame、continuation
dispatch、call/return、直接・相互再帰、static global、array portal、aggregate argument/returnに加え、
enum、struct、任意要素型・多次元固定長配列のlogical aggregate layout、16-bit offset portal、
任意のactivationからの`abort`を使用する。定数offsetはlayoutから直接解決し、動的offsetは
local/globalともportal accessorを使用する。payload処理は共通だが、通常の動的global用accessorは
caller内の復帰PCを使うためlocal用と分かれる。version 1の大きなaggregateは256-cell pageごとに
page-local portalを持つ。sourceのmethod call、macro、文字列、`len`はfrontendで
消費されるためABI機能を追加しない。

2026-10-17以降の既定array portalは、後述のversion 0/1 portalを置き換える。
現在の配置と選択条件は次節を参照。旧headerやorigin selectorの記述は互換経路の仕様として残す。

以下では再帰等に使う動的frameの基本構造を説明する。既定ではglobalへアクセスする閉じた
非再帰関数群を固定global contextで実行する。その配置・call/return・portalの例外は末尾で説明する。
`--disable-static-frames`（`AbiCodegenOptions::static_frames = false`）で全関数を動的frameへ戻せる。
version 0の配列規約は互換APIと基本構造の説明として残し、大きなaggregateにはversion 1の式を使う。
具体的な配置の実装は[frame_layout.rs](crates/bf-compiler/src/backend/frame_layout.rs)、
[static_layout.rs](crates/bf-compiler/src/backend/static_layout.rs)、
呼出し・搬送・dispatchは[backend/codegen](crates/bf-compiler/src/backend/codegen/mod.rs)にある。

## 左向きstackの既定配置（2026-11-02）

既定はselfhostの左stack配置をRustのbit-PC frontier ABIに合わせた配置とする。
`--disable-left-stack`で従来の右stackへ戻せる。compilerとinterpreterは既定で右拡張テープを使う。
予約幅は`--stack-kib N`または`--stack-kib=N`で1〜16383 KiB、省略時256 KiB。
`--limited-tape`で30,000セルへの配置検査を有効にする。左stackでは例えば`--stack-kib=4`も指定し、全静的領域が収まる必要がある。
`--unlimited-tape`で制限を外せる。両指定時は最後が優先。
byte-PCを選ぶCLIでは、stack方向の明示指定がなければ右stackへ戻す。明示的な左stackとbyte-PC／旧context ABIの併用はエラー。APIでbyte-PCを使う場合も`left_stack = false`を指定する。

```text
低アドレス ← [空きstack | next PC | callee locals | saved resume PC | caller locals ...]
            [anchor bank | scalar globals / 小配列 | fixed contexts / portal mailbox | 大配列] → 高アドレス
```

chunk幅は従来のhead＋16 payload cellsを保つ。新しいactivationは負方向へ確保するが、
各chunk内のbyte順とlocal aggregateの並びは反転しない。通常bodyの原点Fは空きPC packetのheadで、
自身のlocalsとsaved resume PCはFの右側、次のcalleeはFの左側に置く。
calleeがN chunksを使う場合、callee原点は`F - N*17`、saved resume PCはcallerのFに残す。
返り値のlaneはcallee/callerのlocal数によらず原点から同じ位置になるため、従来のoutbox共有を保つ。
dispatch、regionの終端選択、anchor scanはこの確保方向を使う。

scalar globalsをanchor側に置き、小さいglobal aggregateは合計65536 logical cellsを上限とする
compact poolにまとめる。入らないaggregateは固定context予約の後ろのheap poolへ置く。
aggregateのbaseは最大256cell境界にalignする。各poolは24bitの論理address空間に収め、
収まらない場合は別poolを追加する。各pool内の複数配列はread/write/exchange・幅ごとのaccessorを共有する。
private CIRで定数address・引数・返値も同じsliceへ付け替える。dynamic indexは元配列の範囲判定後にbaseを加え、
aggregate操作による元offsetの更新順も保つ。公開CIRや`--cir-output`の論理global identityは変更しない。
この共有配置は左stack＋新版portal時に有効。`--disable-global-pool`で前段の配列別rootへ戻し、
`--enable-global-pool`で再有効化できる。APIは`AbiCodegenOptions::shared_global_pool`。
`--disable-array-portal`では共有poolを使わない。
portalの消費型dispatchが生存中のcaller localsを触らないように、左配置では一時workspaceをFの左側へ移し、
global rootには2 chunksのdispatch landing余白を追加する。通常関数のactivationへ常設のportal領域は追加しない。
共有poolのglobal操作がwide accessorだけを通る場合は、このlandingとPC/index用の固定headerを省く。
wide accessorはstack側でcall/returnし、global側ではdispatchしないためである。
global pageはwide metadataとin/out bufferの物理末尾までを17cell単位に丸めて予約する。
幅1/3の自己入力ではheaderは旧136cellから51cellになる。local accessorの一時領域は別規約のまま保つ。
通常global accessorも同じpageを使う構成では従来のheaderを残す。

256 KiBはstackの予約量であり、上限まで使用したことを意味しない。再帰中のoverflow判定を追加するものではなく、
左端を越える実行はBF interpreterのpointer境界エラーになる。
sourceと公開CIR入力の両経路で利用でき、selfhost compiler全体の生成物一致も確認している。
heapのbank選択はforward/backwardの2列のflagを構築し、Scanで要求と応答を搬送する。
nibble時は各fieldを4/8bitへ分解して搬送し、0なら分解とbit判定を省略する。
pageの復路digitは選択先で定数として設定する。上位digitは16-page blockの入口に残し、
下位pageからその入口へ戻った後に消費する。往路や下位pageまで復路digitを搬送しない。
bankの全caseへ長距離transferを複製しないためBFは縮むが、flag構築はbank番号に対して二乗のScan費用がある。
現時点では左配置と共有poolはサイズとRLEの交換条件があるため、通常の右配置を既定とする。
評価は[左stack移植](optimize_logs/RUST_LEFT_STACK_EVALUATION_20261031.md)、
[共有pool・bank Scan移植](optimize_logs/RUST_GLOBAL_POOL_EVALUATION_20261031.md)を参照。

展開BFのサイズを優先する場合は、左stack／共有poolを使い、固定frame・region emission・CIR inlineを
無効にする選択肢がある。nibble等を既定OFFのままにすると、自己入力compilerでは約77.8MBまで縮む。
この構成はnativeの実行仕事が増え、nibble有効版より実行RLEも多い。
`--disable-static-frames --disable-region-emission --disable-function-inline`で選択できる。
詳細と条件別のcounterは[サイズ優先設定の評価](optimize_logs/RUST_BF_SIZE_POLICY_EVALUATION_20261031.md)を参照。

nibble有効時も、遠いsourceのbyte分解では64-case表を繰り返し使用し、page間の連続した
payloadは既存のbit作業領域をmarkerにして直接slide搬送する。byteの詰め直しは行わない。
搬送もcallも行わない動的frameの末端関数ではroute用16cellを省略する。固定contextでは
返路の分解scratchとして使えるため予約を保つ。返り値の配送先はcallee自身の
route幅から推定せず共通caller prefixを使う。call結果を受け取る関数と旧共有portalでは
このprefixを保つため、全ての未使用routeを取り除く変更ではない。
同じサイズ優先設定でnibbleだけONにした自己入力は約106.6MB。
詳細は[nibble・wide headerの縮小評価](optimize_logs/RUST_NIBBLE_COMPACTION_EVALUATION_20261031.md)を参照。

stack chunk幅を比較する実験では、`AbiConfig::new(N)`と
`lower_continuations_with_config_and_codegen_options`で16以上の幅を指定できる。
既定は16のままで、256化は性能改善として採用していない。これはallocationの単位であり、
全activationを一つの一様frameへ変更する指定ではない。
global portal storageは独立した16cell wire単位を保ち、`StaticLayout::global_config()`で確認できる。
幅を変える実験の動的globalアクセスは共有pool/wide portal経路を対象とし、未対応の共用selectorはエラーにする。
`unlimited_tape`指定では関数frameに残っていた30,000cell上限も外すが、左stack予約量の検査は保つ。
比較条件と結果は[stack chunk幅の評価](optimize_logs/RUST_STACK_CHUNK_WIDTH_EVALUATION_20261031.md)を参照。

## 既定array portal（2026-10-17）

Rust backendのsource入力と公開binary CIR入力は、bit-PC frontier上で新版array portalを既定使用する。
`AbiCodegenOptions::array_portal`の既定は`true`。
`--disable-array-portal`で従来portalへ戻せる。`--enable-array-portal`と旧名
`--experimental-array-portal`は有効化指定。`--disable-bit-pc`では従来portalを使う。
通常関数のcall/return規約とportal専用の搬送・局所往復規約は分離する。

- accessorは配列と表現ごとに要求を共有し、`local-combined`方式で往路・復路を局所処理する。
  portal呼出しのために通常関数のactivationを常時拡大せず、必要な一時領域をアクセス時に使う。
- nibble OFFでは数値添字とcountdown選択を使う。nibble ONではcallerが添字をbitへ分解し、
  page/payloadを消費型btreeで選ぶ。添字分解は内部幅可変で、完全8bitの表は6＋2を使う。
- global配列はpage内256 payload cellsを連続配置し、16cellごとのstack headを挟まない。
  local配列はchunkのflagを維持する。両者の物理配置を同一と仮定しない。
- 固定global経路の2〜64cell aggregateはslide搬送を使う。対象外は従来portalへ渡す。
  page境界ではbufferを中継し、幅4以上のpage間搬送もslideで共有する。
- nibble＋static-frameの対応経路は連続packetと目印によるslide搬送で、長距離移動列を共有する。
  `BFC_EVAL_ARRAY_PACKET_SLIDE=0`でこの搬送だけを無効化できる。
- local accessorへの内部Callは、引数だけでなく対象配列のpayloadを暗黙に読む。
  寿命解析でもその読み出しを扱い、添字や入力とaliasする配列要素を準備中に消費しない。

nibble／直接比較／Anchor bankの既定値はOFFのまま。
global recordの2冪stride化も`BFC_EVAL_GLOBAL_RECORD_ALIGNMENT=power2`で選ぶ独立の試作であり、
今回の既定切替には含めない。selfhost BFC backendの生成規約は変更しない。
実装の入口は[array_portal.rs](crates/bf-compiler/src/backend/codegen/array_portal.rs)、
評価と検証は[既定化の記録](optimize_logs/RUST_ARRAY_PORTAL_DEFAULT_EVALUATION_20261017.md)を参照。

### globalの保存copyとportal応答の搬送（2026-10-31）

近傍global scalarの保存copyは、既存のglobal scratchを復元用に使う。
stackへ運ぶのはcopy先の値で、sourceの復元はglobal側で行う。
両端がglobalのcopyも静的位置間で処理し、scratch自身をcopyする操作は従来経路を使う。
nibble有効時はglobal scalarに加え、global aggregateの定数要素から動的frameへのcopyも2桁搬送を使う。

動的wide portalのnibble応答は、resolver終了直後のrootから返す。
cleanup済みのroot内workspaceで分解し、関数frameへ値を戻してから同じrootへ取りに行く往復を省く。
既存のcaller/callee返値規約とframe幅を使う。
評価は[copy・portal搬送の調整](optimize_logs/RUST_PORTAL_TRANSPORT_EVALUATION_20261031.md)を参照。

2026-11-01以降、nibble有効時の動的wide portal応答は、2桁の数値nibbleではなく8本のbitへ分解する。
1のbitだけ重みを加えてcallerへ返すため、1byteあたりの往復は最大30回から8回になる。
rootの既存9セルworkspaceを使い、sourceは消費し、bitとflagは0へ戻す。
resolver終了時点でこの9セルは0なので、応答の分解前に再clearしない。通常の数値nibble copyは初期化を維持する。
callerの返値領域は既存の要求準備で0になっている。要求側のnibbleと固定contextの搬送は変更しない。
評価は[wide portal応答のbit搬送](optimize_logs/RUST_WIDE_PORTAL_RESPONSE_BITS_EVALUATION_20261101.md)を参照。

## 目的

このABIの目的は次のとおりである。

- 関数本体を呼び出し箇所へinlineせず、1回だけ生成する。
- 直接再帰と相互再帰を実現する。
- 関数ごとにコンパイル時に確定する大きさのframeを一括確保する。
- callerのローカル値を個別に`push`せず、caller frameへ残す。
- globalは静的位置に保ち、任意の再帰深度から到達できるようにする。
- global/local aggregateに同じchunk内logical offset変換を使う。
- BFデータポインタが動的位置にあっても、ABI境界で位置を一意に解釈できるように
  する。

このABIは、ソース言語へBrainfuckの物理アドレスやポインタを公開しない。
関数本体を一度生成するのは非inline callの基本方式であり、上位IRのinline最適化を禁止しない。

## 基本定数

1 chunkは、1個のhead cellと固定数のdata cellで構成する。

```text
head | data[0] data[1] ... data[D - 1]
```

以下の定数を用いる。

```text
D = CHUNK_CELLS
S = CHUNK_STRIDE = D + 1
R = ARRAY_RESERVED_CELLS
P = DISPATCH_PORTAL_CHUNKS = ceil(R / D)
```

- `D`はコンパイラbackend全体で一つの値を使用する。
- 一つの生成BF内で異なる`D`を混在させない。
- backendが受け付けるchunk幅は`D = 16`のみとする。
- `AbiConfig::new`は16以外の値を拒否する。
- `R = 16`とする。
- `R`は各配列regionと各frame contextの先頭に置くcompiler-owned protocol cell数である。
- `R`の先頭cellはversion 0 array、version 1 aggregate load/storeの`VALUE_PORT`である。
- `P`は1 chunkになる。

`D`はBFCソースから観測できる値ではない。変更すると物理配置と生成BFは変わるが、
ソースプログラムの意味は変わらない。

## テープ全体の配置

テープは左から次の領域に分ける。

```text
large aligned global aggregates
| small aligned global aggregates (<= 16 payload cells)
| scalar globals
| remote-copy scratch (9 cells)
| anchor chunk
| allocated stack chunks
| frontier chunk
| unused tape
```

概略は次のとおりである。

```text
globals
    |
    v
... | aux data[D] | aux data[D] | anchor=0 abi[D]
                                      |
                                      v
    | flag=1 data[D] | flag=1 data[D] | flag=0 data[D] | ...
         allocated         allocated        frontier
```

anchorより左はコンパイル時に位置が確定するstatic領域、anchorより右は実行時に
伸縮するframe stack領域である。

Rust backendは大きいglobal aggregate、16セル以下のglobal aggregate、scalar globals、
remote-copy scratch、anchorの順に配置する。aggregateの各群では宣言の逆順を保つ。
小さいstructを巨大配列の向こうへ置かず、低番号arenaの順序も維持するための配置である。
logical GlobalId、global initializerの評価順序、portal prefix、総tape容量は変えない。

## Chunk headの役割

同じ物理位置にあるhead cellは、領域ごとに異なる役割を持つ。

| 領域 | headの名称 | 値 | 意味 |
| --- | --- | --- | --- |
| global aligned region | `aux` | 任意 | compiler-ownedなlive cell |
| anchor chunk | `anchor` | 常に0 | static領域とstack領域の境界 |
| allocated stack chunk | `flag` | 1 | 使用中chunk |
| frontier chunk | `flag` | 0 | 最初の未使用chunk |
| frontierより右 | `flag` | 0 | 未使用chunk |

### Global `aux`

global配列はstatic領域にあるため、そのheadをallocation flagとして使う必要がない。
このcellは`aux`として、通常のglobal scalar、定数、またはcompiler用の長寿命一時値を
配置してよい。

```text
aux(global scalar) | reserved prefix | array elements...
```

次をABIの不変条件とする。

- `aux`は配列要素数に含めない。
- `aux`の値は0、1を含む任意のbyteでよい。
- array accessorは`aux`を条件flagやmarkerとして使用しない。
- array accessorはアクセス前後で`aux`の値を保存する。
- デバッグ情報では、`aux`へ割り当てたglobalの論理名を通常どおり記録する。

この規則により、global配列のchunk headはテープ容量上の無駄にならない。
ただしこれは配置上許される再利用である。現行`StaticLayout`はscalar globalsをaggregate群の後へ
まとめて置き、`aux`やaggregate末尾のpaddingへscalarを詰める割当ては行っていない。

### Anchor chunk

anchor headはstack flag laneの左端sentinelであり、常に0を保つ。このcellへ値を
割り当ててはならない。

anchor直後の`D`個のdata cellは配列要素ではなく、compiler-ownedな固定ABI領域と
する。dispatcher、global/frame間の値の搬送、array accessorなどの共有scratchへ
使用してよい。

```text
anchor=0 | abi_scratch[D]
```

anchor headだけは、プログラム実行中に一時的にも非ゼロへ変更してはならない。

## Global aligned region

この節はversion 0互換の`cell[L]`（`1 <= L <= 256`）の配置を説明する。
version 1で256 cellを超えるpayloadには、後述のpage portalを含む式を使う。

global配列の先頭head位置を`A`、論理添字を`i`とする。先頭から`R`個の論理data slotは
配列要素ではなく、array accessor用の予約prefixである。最初のslotは`A + 1`にある。
要素の物理位置は次である。

```text
slot(i)   = R + i
chunk(i)  = floor(slot(i) / D)
within(i) = slot(i) mod D

address(A, i) = A + chunk(i) * S + 1 + within(i)
```

defaultの`D = 16`、`R = 16`では、最初のchunk全体がportalで、配列要素は次のchunk
から始まる。

```text
A+0  aux
A+1  VALUE_PORT
...
A+16 portal[15]
A+17 aux
A+18 array[0]
...
A+33 array[15]
```

配列長`L`が使用するchunk数は次である。

```text
array_chunks(L) = ceil((R + L) / D)
```

最後のchunkで配列長を超えるdata cellはpaddingである。compilerは、その配列の
accessorがpaddingへ触れないことを保証できる場合、別のstatic scalarをpaddingへ
配置してよい。

実行時添字が`0..L`を外れた場合は、BFC言語仕様どおり未定義動作である。物理的な
paddingの存在によって範囲外アクセスを有効にしてはならない。

## Stack flag lane

anchor headの位置を`H`とする。最初のstack chunk headは`H + S`にある。

stackには常に次の形の連続したflag列が存在する。

```text
H:       0                 anchor
H + S:   1                 allocated chunk 0
H + 2S:  1                 allocated chunk 1
...
F - S:   1                 last allocated chunk
F:       0                 frontier
```

`F`は最初の未使用chunk headであり、抽象的なstack pointerに相当する。数値としての
`F`をcellへ保存する必要はない。

次を不変条件とする。

- anchorからfrontierまでのstack flagはすべて1であり、途中に0を含まない。
- frontier flagは0である。
- frontierより右の未割り当てflagは0である。
- frameの確保・解放を除き、stack flagを変更しない。
- helperがflag laneを走査するとき、すべてのflagを保存する。

## Anchorとfrontier間の移動

### Frontierからanchor

処理開始時のBFデータポインタを`F`とする。

```text
pointer -= S
while current_flag != 0:
    pointer -= S
```

ループ終了時、ポインタはanchor `H`にある。

### Anchorからfrontier

処理開始時のBFデータポインタを`H`とする。

```text
pointer += S
while current_flag != 0:
    pointer += S
```

ループ終了時、ポインタは現在のfrontier `F`にある。

上記はflag laneの走査規約である。現行emitterのglobal helperはdispatch context base
`C = F - P * S`を基準にし、anchor経由でglobalへ移動して同じ`C`へ戻る。

### Frame/global間のbyte搬送の生成方式

Rust backendは既定でunary搬送を生成する。interpreterのRemoteTransferは
Scanを含む転送loopを一括実行するため、byteの分解と転送loopの本数を減らせる。
`bfc --enable-nibble-transfer`で従来の方式を選択できる。
global scalarからframeへのcopy、global portalのload返値、および要求offsetのlow/high byteを
二つのnibbleへ分解し、各byteの値に依存するstack往復を最大30回に抑える。
動的wide portalの応答だけは上記のbit搬送を使い、最大8回に抑える。
汎用portal経路ではaccessor/resumeのlow PC byteにも適用する。
store payloadと汎用経路のhigh PC byteはunaryのままとする。
小さいhigh byteでは分解費用が増えるため、nibbleは引き続き選択式とする。
RemoteTransferのない実行系でBF命令数を抑えるための選択肢であり、
実行時間の優劣は値と移動距離に依存する。

libraryでは`AbiCodegenOptions::nibble_transfer`で指定し、
`lower_continuations_with_codegen_options`または
`lower_continuations_with_profile_and_codegen_options`へ渡す。
既存のoptionsなしAPIもunaryを既定とする。
source/CIR、通常/圧縮BF、profile付き出力で共通の指定である。
通常ABIではframe/static配置とscratch予約、offset分解、windowのbase-16移動は変更しない。
experimental固定frameの動的callerとのcall/returnにもnibbleを適用する。
global portalがないprogramでもこのcall境界がある場合は、引数分解用のroute chunkを予約する。
stage2のBFC製backendの設定ではない。

### 選択式の直接比較とAnchor16

`--enable-inplace-compare`と`--enable-anchor-bank`は、いずれも既定OFFの独立したBF生成optionである。
nibble搬送と併用でき、通常/圧縮BFとprofile付きBFで同じ配置を使う。
libraryでは`AbiCodegenOptions::inplace_compare`と`AbiCodegenOptions::anchor_bank`を指定する。
CIRの意味・slot割当て・inlineの採否は変更せず、`--cir-output`の内容も変えない。

直接比較では、異なる二つの`Address::Frame`をoperandに持つ`Compare`または`SubWithBorrow`について、
そのslotだけを次の4-cell bankへ拡張する。他のscalar slotは1 cellのままとする。

```text
zero | value | flag | zero
```

bank全体を同じdata chunk内に収め、chunk headをzeroやflagとして使わない。
左右のoperandをABI Scratchへ搬送せず、元のvalue cellで破壊的比較を行う。
左valueの直前のzero、右valueの直後のflag、さらにその直後のzeroを使うことで、
異なる距離にあるoperandでも二つの出口を同じ結果処理へ接続できる。
zeroは書き換えず、flagは比較終了時に0へ戻す。結果の配送と必要なoperand保存copyは従来通りである。
`SubWithBorrow`の差はprivateなABI Restoreに保持し、従来と同じ順序で差・borrowを配送する。

同一operand、global/ABI/aggregate elementでは
従来のScratch0..3方式を使う。公開バイナリCIRはflat frame全体を一つのaggregateとして保存するため、
**この入力経路の比較には直接比較を適用しない**。連続領域へのportal accessやaggregate copyの
意味を保つための制約である。直接比較の追加cellとchunk内のpaddingはframe容量の検査に含める。

Anchor16では、従来のstatic prefixの後にstride `S=17`間隔で16個のanchorを置く。
globalとremote-copy scratchのabsolute positionは従来通りで、static領域は255 cells増える。
canonical anchorは左端、stack開始位置を決める`anchor_head`は右端とする。
全anchorのheadは0に保ち、起動時に次の二つのlaneを初期化する。

- `anchor[i]+1`は全て1。globalへ向かう際に到着した位相のcellだけ0にし、復帰時に1へ戻す。
- `anchor[i]+2`は`i=0`だけ0、それ以外は1。canonical anchorまでのguide走査に使う。

contextからglobalへは、現在のframe内の最上位の使用済みheadから`16*S=272`刻みでbankへ走査し、
位相を記録してguide laneでcanonical anchorへ移動する。
globalからの復帰では位相の0を探して1へ戻し、その位相のhead列を272刻みで走査してfrontierを求める。
call/returnが管理する通常の使用済みhead=1/free head=0をそのまま使い、stack側へ新しいheaderは追加しない。
anchor bank全体とその後のmain frameをテープ容量の検査に含める。
既定の固定global contextとも併用できる。固定領域をbankの前に予約し、bank全体を動的stackの
直前へ移す。固定context間の移動は定数距離のまま、動的stackとの境界だけAnchor16を使う。
公開CIRにもAnchor16は適用できる。

これらは論理RLE op数を減らすための選択肢である。
frameの拡大は初期化・掃除・navigationの費用を変え、直接比較と新navigationは既存interpreterの
Compare/RemoteTransfer認識から外れる場合がある。今回のcompiler入力では併用によりRLE opが減った一方、
全最適化ONのnative実時間は増えた。実測条件は[比較＋Anchor16の記録](optimize_logs/RUST_INPLACE_COMPARE_ANCHOR_20261005.md)を参照。

## Function frame

各関数について、compilerは`FunctionDescriptor`とそこから構築する`FrameLayout`で次を管理する。

```text
function entry continuation
frame chunk count K
parameter locations
local scalar locations
dynamic-index local array regions (v0)
dynamic-projection local aggregate regions (v1)
expression temporary locations
common header locations
aggregate return outbox size and locations
global portal request staging locations (when needed)
```

一つのactivationが使用するchunk数`K`はコンパイル時定数である。再帰の深さだけが
実行時に変化する。`K`にはcommon headerと、その関数がcallerとして使用するaggregate
return outboxも含む。outbox、parameter、local、temporaryの物理領域は重複させない。

現在のframeが`K` chunkを使い、そのfrontierが`F`であるとき、frame bottom headは
次になる。

```text
B = F - K * S
```

frame bottomから数えた論理data cell `q`の位置は次である。

```text
frame_address(F, K, q)
    = F - K * S
      + floor(q / D) * S
      + 1
      + (q mod D)
```

したがって、現在のframeにあるscalar `FrameSlot`は、frontierからの負のコンパイル時定数offsetとして
アクセスできる。aligned aggregate region内の定数projectionも、region baseとlogical offsetから
物理位置をcompile timeに決定できる。

frame内の大分類は低addressから次の順とする。

```text
B | aligned aggregate regions | scalar parameters / locals / temporaries | outbox high chunks ... chunk 1 | chunk 0 | route staging (optional) | dispatch context | F
```

outboxを持たない関数ではその領域を省略する。scalar領域をcontext寄りへ置くことで、
大きなlocal aggregateがあっても式評価と16-bit offset計算のpointer移動を増やさない。
個々のparameter/local配置は
`FrameLayout`で決めるが、dispatch contextとoutbox logical chunk 0のfrontier
相対位置は全関数で共通にする。

### Global portal request staging

program内にglobalの動的portal操作が一つでもある場合、`build_layouts_with_route`は全関数の
dispatch context直下に16 data cell（1 chunk）のroute stagingを予約する。
local portalだけのprogramや、globalを定数位置からしか操作しないprogramでは予約しない。
`Q = route_chunks`とすると、同じprogramの全frameで`Q`は1または0の共通値になる。
`--enable-nibble-transfer`の有無ではこの予約量は変わらない。

```text
route base head = C - Q * S
0  OFFSET_LOW
1  OFFSET_HIGH
2  VALUE
3  reserved (generic protocol: ACCESSOR_LOW)
4  reserved (generic protocol: ACCESSOR_HIGH)
5  RESUME_LOW
6  RESUME_HIGH
7..15 transfer scratch
```

callerが要求をここへ構築する。通常の動的frameでは、対象globalとload/store種別ごとのrouterが
OFFSET_LOW/HIGHとVALUEの3 byteだけをroot portalへmoveする。RESUME_LOW/HIGHはcaller内に残す。
routerはglobal側で既知の共有accessor PCとglobal選択番号を設定する。
共有accessorはpayload処理後、その選択番号から局所countdownでglobal固有の復帰処理を選ぶ。
復帰処理がcallerへ戻って保持したresume PCをNEXT_PCへ移し、site固有のdelivery/advanceを再開する。
全体dispatcherへの追加訪問やglobalごとのpayload resolver複製は必要ない。
選択表のloop gateにはPcLow/Conditionを使い、callerのactivation ReturnPcを保持する。

動的callerで対象globalが257個以上、または追加hidden IDが収まらない場合は、
ACCESSOR/RESUMEの4 PC byteも送る汎用protocolへ戻る。
固定contextの共有request/returnは末尾で説明する。
route予約量は両方式とも16 cellsである。global側のRETURN_PC_LOWは新方式では0..255の
global選択番号、汎用方式ではresume PC低byteを表す。frame/local portalのreturn PC解釈は従来通り。
この領域はoutboxとcontextの間に入るため、outbox位置の計算にも`Q`を含める。

`V = ceil(value_cells / D)`、`O = outbox_chunks`とすると、scalar `FrameSlot(i)`の位置は
`C - (V + O + Q) * S + floor(i / D) * S + 1 + (i mod D)`である。
上の`frame_address(F, K, q)`の`q`はframe bottomからのdata cell番号であり、aggregate領域等を
除いて採番する`FrameSlot`の番号`i`とは区別する。

## Common frame header

各frameの最上位`P` chunkに、array portalと同じ16 logical cellのdispatch contextを置く。
frame frontierを`F`、context base headを`C`とする。

```text
C = F - P * S

field_address(C, j)
    = C
      + floor(j / D) * S
      + 1
      + (j mod D)

j=0   VALUE
j=1   ACTIVE
j=2   PC_LOW
j=3   PC_HIGH
j=4   NEXT_PC_LOW
j=5   NEXT_PC_HIGH
j=6   CONDITION
j=7   RESTORE
j=8   BRANCH
j=9   INDEX
j=10  RETURN_PC_LOW
j=11  RETURN_PC_HIGH
j=12  SCRATCH_0
j=13  SCRATCH_1
j=14  SCRATCH_2
j=15  SCRATCH_3
```

このlogical field順とarray portalのfield順を共通化し、16個のfieldを1 chunkに配置する。

### `ACTIVE`

現在のframeがdispatcherの実行対象である間は1とする。trampolineのBFループは、
反復終端で次に実行するframeの`ACTIVE`を指す。

`main`を終了するときはmain frameの`ACTIVE`を0にし、そのcell上でtrampoline
ループを終了する。

### `PC_LOW`と`PC_HIGH`

backendがcontinuationへ割り当てたdispatch codeをlittle endianの16 bit値として保持する。

```text
pc = PC_LOW + 256 * PC_HIGH
```

- continuation ID 0は通常のdispatch対象に使用しない。
- 有効なcontinuation IDは`1..=65535`とする。
- 初期loweringはlow byteとhigh byteを順に照合する16 bit dispatchを使用する。
- backendは意味を保つ範囲でpage/slot countdownへ置換してよい。
- continuation IDの物理的な番号付けはcompiler内部仕様である。

現行`DispatchEncoding`は密なID集合のpage幅を均衡化し、portal関係のentryを優先して番号を付ける。
必要に応じてpage内の順序も反転するため、cell内のcodeをそのままCIR上の論理IDと解釈してはならない。

### `NEXT_PC_LOW`と`NEXT_PC_HIGH`

continuation bodyが次に実行するIDを書くstaging registerである。dispatcherは一つの
continuationを実行した後、`NEXT_PC`を`PC`へmoveして次の反復へ入る。現在の`PC`は
continuation選択時に0へclearするため、同じdispatcher反復で次のcontinuationまで
誤って実行しない。

### `RETURN_PC_LOW`と`RETURN_PC_HIGH`

callee frameではcallerのresume continuation、array portalではaccess site固有の
resume continuationを保持する。return helperはこの値を次のcontextの`NEXT_PC`へmove
する。

### `VALUE`

scalar関数の戻り値と、calleeからcallerへscalar値を渡すinboxを兼ねる。

- `cell`関数はreturn前に自身の`VALUE`へ戻り値を置く。
- return処理はcalleeの`VALUE`をcallerの`VALUE`へ移す。
- callerのreturn continuationは自身の`VALUE`から結果を読む。
- `void`関数はcallerの`VALUE`を0にする。
- 配列やstructなど、複数cellのaggregate戻り値には`VALUE`を使用しない。

### ABI work cells

`CONDITION`、`RESTORE`、`BRANCH`、`INDEX`、`SCRATCH_0..3`はdispatcherとABI helperだけが
使用する。continuation bodyへ通常制御を渡す時点ではすべて0でなければならない。
array accessor中の`INDEX`とscratchは例外で、resume continuationが回収時にclearする。

parameter、local、temporaryをこの16 cellsへ割り当ててはならない。

## Frame内の動的添字配列region

定数添字だけを使うlocal配列は、各要素を通常の`FrameSlot`へscalarizeできる。この
場合は配列固有のbase head、head alignment、`R`個のreserved prefixを持たず、各要素を
frontier-relativeなコンパイル時定数offsetで直接読み書きする。

以下のregion layoutは、第7段階で動的添字のarray accessorに渡すlocal配列に対する
規約である。そのようなlocal配列のbase headは必ずchunk headへalignする。base head
直後の`R`個はglobal配列と同じ予約prefixとし、配列の最初の要素はその後へ置く。

```text
base flag=1 | reserved prefix | local_array...
```

要素位置の変換はglobal aligned regionと同じである。

```text
slot(i) = R + i
element_offset(i) = floor(slot(i) / D) * S + 1 + (slot(i) mod D)
```

違いはbase headの求め方だけである。

- global配列のbaseはanchorより左の静的絶対位置である。
- local配列のbaseは現在のfrontierからの負の定数offsetである。

scalar localはchunk headへalignする必要はない。compilerはframe内の任意のdata cellへ
配置してよい。ただし動的添字を持つ配列のbaseだけは必ずhead alignedとする。

配列の末尾paddingへscalar localを配置してよいが、配列accessorは宣言長を越えて
paddingへ触れてはならない。

## Array accessor contract

global配列とlocal配列のaccessorは、同じchunk内添字変換とpointer-relativeなregion
layoutを使用する。version 0の基準案では、callerがデータポインタを対象配列regionへ
合わせて共有accessorへ制御を渡す。

```text
array region prefix:
    0   VALUE_PORT
    1   ACTIVE
    2   PC_LOW
    3   PC_HIGH
    4   NEXT_PC_LOW
    5   NEXT_PC_HIGH
    6   CONDITION
    7   RESTORE
    8   BRANCH
    9   INDEX
    10  RETURN_PC_LOW
    11  RETURN_PC_HIGH
    12  QUOTIENT / SCRATCH_0
    13  REMAINDER / SCRATCH_1
    14  PHASE / SCRATCH_2
    15  ZERO_FLAG / SCRATCH_3
```

frameとarrayで同じfield番号を使用し、共通dispatcherを使う。独立したarray専用
dispatcherは生成しない。

accessorは次を満たさなければならない。

- base headを配列要素として扱わない。
- global `aux`を変更しない。
- local stack flagを変更しない。
- loadは選択要素を保存したまま`VALUE_PORT`へcopyする。
- storeは選択要素だけを上書きする。
- source上のindexを保存する必要がある場合、frontendが一時cellへcopyする。
- helper自身がindex一時値を消費してよい。
- 汎用helperはreturn continuation PCをaccessor側の`PC`へ戻す。動的global用helperは
  前述の局所global選択表でcallerへ戻し、保持したresume PCで再開する。
- helper終了時のpointerは、array regionに規定されたdispatch位置へ置く。

汎用経路のload制御遷移は次とする。通常の動的globalは前述のPC保持方式を使う。

```text
caller continuation at frame:
    array.return_pc = call-site-specific resume continuation
    array.index = runtime index
    array.next_pc = ARRAY_COPY
    array.active = 1                 // 独立ACTIVEを使うlayoutの場合
    pointer = array dispatch position

ARRAY_COPY continuation:
    (quotient, remainder) = divmod(array.INDEX, D)
    array.VALUE_PORT = copy(array[quotient * D + remainder])
    array.next_pc = array.return_pc
    pointer = same array dispatch position

resume continuation at array:
    result = array.VALUE_PORT
    clear array protocol cells
    if global array:
        move by call-site-known constant distance to anchor
        scan anchor -> current frontier
    if current-frame local array:
        move to array base head
        scan stack flags right -> current frontier
    continue at current frame dispatcher
```

resume continuationはcall siteごとに生成され、対象がglobalかlocalか、globalなら
そのbaseからanchorまでの静的距離を知っている。したがって共有accessorはregionの
種類もcaller frameの位置も知る必要がない。再帰時もlocal配列のprotocol cellは各
activationのframe内に別々に存在する。

global配列のprotocol cellは全activationで共有されるが、問題にはならない。
`ARRAY_COPY`と対応するresumeまでをnon-reentrantなABI操作とし、その途中でuser関数を
callしたり、別のarray accessorへ制御を渡したりしないためである。

この方式では、accessorからfrontierへ戻る処理まで共有する必要はない。accessorは
array側のPCをreturn continuationへ変更するだけであり、そのcontinuationがpointerを
normalizeする。関数本体と`ARRAY_COPY`本体はどちらも1回だけ生成される。

`VALUE_PORT`は配列要素とは別のhidden data cellである。global `aux`はlive valueを
保持でき、localのheadはstack flagなので、どちらもportとして上書きしてはならない。
callerは値を回収した後にportを0へ戻す。store helperのsource portも終了時に0へ戻す。

version 0ではruntime region handleを導入しない。

version 0ではsource-level pointer/referenceを導入せず、共有array accessorが必要とする
間接操作はこのcompiler-owned protocolへ限定する。

初期loweringは、最大宣言長を持つ配列に合わせたchunk/withinの二段静的dispatchを
`ARRAY_COPY`内に1回だけ生成する。短い配列の有効添字は同じprefixを使って共有できる。

## Version 1 aggregate region

version 1はversion 0のaligned array regionを、flatten済みaggregate payloadを持つregionへ
一般化する。source型のlogical layoutは次である。

```text
cells(cell)       = 1
cells(enum E)     = 1
cells(struct S)   = declaration orderでのfield cell数の合計
cells(T[N])       = N * cells(T)
```

structはfield宣言順、配列はrow-majorでflattenする。`T[N][M]`は長さ`N`のouter arrayであり、
各要素は長さ`M`のinner arrayになる。enumのnominal identityとstruct field型はfrontendで検査し、
ABIはscalar leaf列と総cell数だけを扱う。

aggregate rootの先頭headを`A`、flatten済みpayload offsetを`o`とする。version 1では、
長いpayloadのために256 logical cellsごとにpage-local portalを挿入する。page 0のportalは
aggregate rootのprotocol prefixを再利用し、page 1以降は各pageのpayloadの直前に独立した
protocol prefixを持つ。page portalのprotocol cellはABI操作の入口で必要なfieldだけ初期化し、
non-reentrantなaccessが終わった後も0以外の値を残してよい。

```text
page(o)       = floor(o / 256)
within_page   = o mod 256
page_chunks   = ceil(256 / D)
page_span     = page_chunks + P
portal(A, p)  = A + p * page_span * S
slot(o)       = P * D + floor(within_page / D) * D + (within_page mod D)

address(A, o) = portal(A, page(o)) +
                floor(slot(o) / D) * S + 1 + (slot(o) mod D)
```

従ってregionが`L > 0` cellを持つときの物理chunk数は次である。

```text
aggregate_chunks(L) = ceil(L / D) + ceil(L / 256) * P
```

protocol prefix、chunk head、paddingはpayload cell数に含めず、aggregate copyでも読み書き
しない。zero-size aggregateはregionを確保せず、copyも行わない。現行backendはlocal aggregateを
一律にaligned regionへ置く。nested arrayごとにprefixを重ねず、aggregate rootと256-cell page
だけがportalを持つ。

### Flat logical offset

sourceの各array indexは1 cellのままとする。frontendがindexを左から右に一度ずつ評価した後、
backendは次の式をcompiler temporaryで計算する。

```text
o = constant field/subobject offset
for each dynamic array projection from outer to inner:
    o += index * cells(indexed element type)
```

Continuation IRが表現できるaggregate payloadは最大65,536 cellであり、`o`の値域は
`0..=65,535`なのでlittle-endianの2 cellで十分である。この2 cell値はsourceから構築、保存、比較、
returnできる整数型ではなく、portal呼出しの間だけ存在するcompiler-owned値である。

既定compileと`*_unbounded` APIは右拡張テープを前提とする。
`AbiCodegenOptions::unlimited_tape = false`／`--limited-tape`で30,000-cellの配置検査を有効にする。
左stackの予約幅はこれと独立した有限領域であり、activationが予約内に収まる必要がある。

version 1では共通contextのlogical fieldを次のように解釈する。

```text
j=9   OFFSET_LOW       // version 0 INDEXと同じ位置
j=12  OFFSET_HIGH      // version 0 SCRATCH_0と同じ位置
j=13  SCRATCH_1
j=14  SCRATCH_2
j=15  SCRATCH_3
```

offset計算中に追加scratchが必要ならanchor scratchまたはfunction temporaryを使用する。
通常continuationへ制御を戻す前に`OFFSET_LOW`、`OFFSET_HIGH`、scratchを0へ戻す。
version 0の1次元`cell[N]` accessは`OFFSET_HIGH = 0`、`OFFSET_LOW = INDEX`として表せる。

### Aggregate accessor contract

portalのprimitive operationは、region payload内の1 logical cellを16-bit offsetでload/storeする。
offsetのhigh byteはpage番号、low byteはpage内offsetとして扱う。high byteが0のときはrootから
直接payload dispatchし、high byteが0でないときはpage resolverが
page番号をlow/high nibbleへ分け、最大16 page単位の固定距離でrequest fieldを移す。payload全体や
中間pageの値は交換しない。

```text
load_cell(region, o):
    VALUE_PORT = copy(payload[o])

store_cell(region, o, VALUE_PORT):
    payload[o] = move(VALUE_PORT)
```

複数cell subobjectのload/storeは、call siteがbase offsetを一度計算し、offsetをincrementしながら
logical leaf順にprimitive operationを繰り返す。RHSは最初のstoreより前にcaller-owned temporaryへ
完全にsnapshotする。load/store列の途中ではuser continuation、function call、別regionのportalを
実行しない。このnon-reentrant規則により、sourceからはaggregate accessを一回の不可分な値copy
として観測する。

継続するleaf copyのoffsetはcaller frameの2 cell temporaryへ保持する。各primitive callでその値を
region prefixの`OFFSET_LOW/HIGH`へcopyし、portalがprefix側を消費・clearした後、resume continuationが
caller側offsetをincrementする。portal contextへ次回用offsetをliveなまま残さない。

accessorはさらに次を満たす。

- `0 <= o < payload_cells`のとき対応するpayload cellだけを読み書きする。
- sourceの範囲外indexは未定義動作だが、有効offsetでprotocol、head、paddingへ触れない。
- global `aux`とlocal stack flagを保存する。
- offset値、`VALUE_PORT`、使用したscratchをresume時に0へ戻す。
- global/local regionからcurrent frameのcontext baseへ戻る。globalはanchor/frontier走査、
  current-frame localは既知のcontext間距離を使う。

page resolverは次のfieldと内部scratchをpage portal間で移動する。

- 往路: `INDEX`、store時の`VALUE_PORT`、page counterのnibble、復路用の`RESTORE`/scratch。
- 復路: load時の`VALUE_PORT`と復路用counter。

`OFFSET_HIGH`をlow/high nibbleへ分解し、high nibbleは16 page、low nibbleは1 pageの固定距離
移動回数として消費する。選択pageでversion 0と同じlow-byte countdownを一度だけ実行し、
access後はlow nibble、high nibbleの順に逆方向へ戻る。これにより、遠いpageでもrequest fieldを
1 pageずつ255回移す必要がない。
このためpage portalはaccess中に別のuser codeや別regionのaccessorから再利用されないことが
必要である。範囲外offsetは未定義動作なので、存在しないpageへ進む場合の値は保証しない。

version 0の全要素を列挙するstatic accessorは256要素を前提にしているため、そのまま大きな
aggregateへ拡張しない。version 1 accessorは16-bit logical offsetを消費するcountdown、moving-index、
または同じcontractを満たす別実装を使用する。これはsource-level pointerを導入しない。

### Arrays of struct and alternative layout

canonical ABI layoutはrow-majorのarray-of-structである。例えば`Node[N]`のlogical offsetは
`index * cells(Node) + field_offset`になる。backendはprogram全体を同時に変換し、全access/copyの
意味を保てる場合に限りstruct-of-arraysなど別の物理layoutを最適化として選んでよい。その選択を
sourceから観測したり、異なるlayoutのaggregateを同じportal contractで混同したりしてはならない。

## Source-level referenceを持たない規則

version 0とversion 1のBFCは、次を持たない。

- address-of演算子`&`
- dereference演算子`*`
- pointer型
- reference型
- aggregateやlocalのaddressを整数へ変換する操作

したがって、local aggregateまたはscalar localのaddressをcalleeへ渡したり、returnしたり、
globalへ保存したりできない。

関数間のaggregate受け渡しは値渡しと値返しを使用する。`inout`引数は導入せず、
method callも含めて明示的な値返しと代入を使用する。

## Aggregate value

固定長配列とstructを、複数cellからなるaggregate valueとして扱う。version 0互換の`cell[N]`に加え、
現行version 1実装はenum leaf、struct、任意要素型・多次元配列を扱う。

```text
AggregateType {
    cell_count: compile-time constant
    alignment: chunk head alignment when dynamically indexed
}
```

source-levelな意味はcopy semanticsとする。

- aggregate引数はcalleeが所有するparameter領域へcopyする。
- aggregate戻り値はcallerが所有するresult領域へ値として返す。
- calleeがparameterを変更してもcallerの元の値は変更しない。
- callerのaggregateを書き換えたい関数は、変更後の値をreturnし、callerが代入する。
- compilerは観測可能な意味を変えない範囲でcopy elisionまたはmoveを行ってよい。
- aggregateの`==`、順序比較、暗黙のscalar変換は別途定義しない限り認めない。

想定するsource表現は次のようなものである。

```c
cell[100] transform(cell[100] source) {
    cell[100] result;
    // ...
    return result;
}

buffer = transform(buffer);
```

同じnominal aggregate型同士の全体代入を認め、右辺を完全に評価してからcopyする意味とする。
compilerは同じ意味になるmoveとcopy elisionを行ってよい。文字列は`cell[N]`のaggregate
initializerであり、末尾NULや専用runtime metadataを追加しない。

## Aggregate return outbox

各frameは、その関数が呼び出す関数のaggregate戻り値を受け取るoutboxを持てる。
必要な最小容量はcall siteの戻り型からコンパイル時に計算する。

```text
minimum_outbox_cells(function)
    = そのfunction内の全call siteにおける最大aggregate return size

outbox_cells(function) >= minimum_outbox_cells(function)
outbox_chunks(function)
    = ceil(outbox_cells(function) / D)
```

aggregateを返すcall siteがない関数では、`outbox_cells = 0`にできる。
実際の予約容量は`FunctionDescriptor::outbox_cells()`に従う。通常のsource loweringは必要な
call結果の容量を計算するが、`--cir-input`のadapterは全関数の最大aggregate return sizeを
各関数へ与える。公開IRも必要量以上のoutboxを指定できる。

outboxを使う関数は、dispatch contextと任意のroute stagingの直下から必要chunk数を予約する。callerの
frontierを`F_parent`、context baseを`C_parent`、outbox chunk数を`O`とする。

```text
C_parent = F_parent - P * S
O = outbox_chunks(function)
Q = route_chunks                  // program共通、global portalありなら1、なければ0

outbox_chunk(i)  = floor(i / D)
outbox_within(i) = i mod D

outbox_address(C_parent, i)
    = C_parent
      - (Q + 1 + outbox_chunk(i)) * S
      + 1
      + outbox_within(i)
```

logical chunk 0をroute staging（なければdispatch context）の直前に置き、番号が増えるほど左へ伸ばす。この逆向き
配置により、callerが確保したoutbox全体の大きさ`O`に依存せず、calleeは同じ定数offsetで
`parent.outbox[i]`へ書ける。frame layoutはこの範囲を先に予約し、parameter、local、
temporaryを別領域へ配置する。

callerはcall前に、自身のframeへ必要な最大outboxサイズを確保済みである。callee
frontierを`F`、callee frame sizeを`K` chunkとすると、parent frontierは次である。

```text
F_parent = F - K * S
```

calleeは自身の`K`と共通outbox offsetを知っているため、pointer値を受け取らずに
parent outboxへaggregateを構築できる。

```text
callee aggregate return:
    parent.outbox[0..N] = return value
    deallocate callee frame
    resume caller continuation
```

再帰呼び出しでは各activationが別のoutboxを持つため、global scratchへ戻り値を置く
方式と異なり、深いcallによる上書きが起こらない。

### Copy elision

calleeは、return対象の一時aggregateを自身のframeへ作ってからcopyする代わりに、最初から
parent outboxをreturn objectのstorageとして使用してよい。

caller continuationはoutboxから最終destinationへcopyする。ただしdestinationの
lifetimeと次のcallが競合しない場合、compilerはdestinationをoutboxへ割り当てて
このcopyも省略してよい。

一つの式で複数のaggregate戻り値を同時に保持する必要がある場合、最初の結果を通常の
local temporaryへ退避してから次のcallを行うか、複数のoutbox slotをframe layoutへ
確保する。

### Aggregate argument

aggregate引数のdestinationはcallee frame内のparameter regionとして静的に決まる。
callerはcaller側の値を、次に使うcallee parameter regionへcopyする。現行emitterはglobalからの
copyでもcallerへ戻れるよう、calleeのallocation flagを立てる前に引数をcopyする。

引数がcall後に不要であり、frame layout上安全な場合はmoveまたはstorage共有へ
最適化してよい。source-levelには常に値渡しとして見える。

Rust source loweringはinline候補の選択後、割り当て前に1〜16cellのaggregate引数を
既存の`ParameterLocation::AggregateElement`によるfield引数へ分ける。
caller側は各fieldをscalar operandとして渡せるため、一時aggregateへの詰め直しを
scalar replacementとcopy forwardingで省ける。calleeのparameter regionと返値規約は維持し、
元の値がliveなら保存copyを行う。引数式の評価順やsnapshotの値渡し契約は変えない。
0cell、16cell超、wholeとfieldのparameterが重なる場合は従来表現を使う。
割り当て済みの公開CIRへこのpassを再適用せず、公開binary opcodeの追加もない。
`BFC_EVAL_ARGUMENT_FIELDS=0`で比較用に無効化できる。

## Frame確保

calleeが使用するchunk数を`K`とする。確保をfrontier基準の擬似コードで表すと次のようになる。
現行emitterはcontext相対で同じflag位置へ書く。

```text
repeat K times:
    assert current head == 0       // debug loweringのみ
    current head = 1
    pointer += S
```

終了時のポインタ位置がcalleeのfrontierになる。

新しいcallの引数を書き込む前は、未使用chunkのdata cellが0であることを不変条件とする。program開始時はBF tapeの初期値、
再利用時はreturn処理によるclearで保証するため、通常のallocationではdataを再clear
しない。

実行を始めるcallee frameは次の状態にする。これは実際の書込み順を示すものではなく、
現行emitterは引数をcopyした後にflagとcontextを初期化する。

```text
ACTIVE = 1
PC = 0
NEXT_PC = callee entry continuation
RETURN_PC = caller resume continuation
VALUE = 0
ABI work cells = 0
parameters = 左から右に評価済みの引数
locals = 0、または宣言initializerの値
```

通常のrelease buildではテープ右端の実行時検査を行わない。利用可能領域を越えた
frame確保は未定義動作とする。debug loweringはfrontier guardを検査してよい。

## Call convention

callerのcontinuation bodyはcall前に引数を左から右へ評価する。call terminatorは次を
行う。

```text
copy evaluated arguments into future callee parameter storage
mark callee frame chunk flags
initialize callee context (ACTIVE = 1, PC = 0, VALUE/work cells = 0)
callee.RETURN_PC = return continuation
callee.NEXT_PC = function entry continuation
pointer = callee context base      // dispatcher epilogueでcallee.ACTIVEへ進む
```

caller frameはstack上に残り、scalar、local array、temporaryを個別にpushしない。
calleeがreturnするまでcallerの値は変更されない。

aggregateを返すcallでは、caller frameが十分なoutboxを持つことを
frame layout構築時に保証する。引数のcopyが終わるまではcallerのfrontierを保ち、
globalからcallerへ戻るflag scanが未実行のcalleeを選ばないようにする。

再帰呼び出しでも同じ関数用の新しいframeを確保するため、static local cellの上書きや
特別な再帰判定は必要ない。

version 0の初期実装はtail call optimizationを行わない。後から、戻り先が同じでframe
layout上安全な場合にcaller frameの解放とcallee frame確保を統合してよい。

## Return convention

calleeのframe chunk数を`K`、callee frontierを`F`とする。caller frontierは次である。

```text
F_parent = F - K * S
```

return処理は次を行う。

```text
scalar returnなら caller.VALUE = callee.VALUE
aggregate returnなら caller.outbox = callee return object
caller.NEXT_PC = callee.RETURN_PC
clear callee frame data
clear callee frame flags
pointer = caller context base      // dispatcher epilogueでcaller.ACTIVEへ進む
```

return先はcalleeの`RETURN_PC`に保持するため、return addressを別のvalue stackへpush
する必要はない。dispatcher epilogueがcallerの`NEXT_PC`を`PC`へmoveする。

calleeは自身のframe size `K`と、全frameで共通なcaller `VALUE`のfrontier相対位置を
知っているため、callerの関数種類を知らなくても戻り値を転送できる。

source-levelのmainにある`return;`とmain末尾への到達は`Terminator::Halt`へloweringする。
IR-levelの`Return`はmainでは不正であり、`Halt`がmain frameの`ACTIVE`を0にしてprogramを終了する。

## Continuation dispatcher

関数本体は、callの前後などで複数のcontinuationへ分割する。各continuationは一度だけ
BFへ生成する。

```text
Continuation:
    body instructions
    terminator = Goto | Branch | Call | Return
               | ArrayLoad | ArrayStore
               | AggregateLoad | AggregateStore
               | Abort(v1) | Halt
```

dispatcherは、現在contextの16 bit `PC`をhigh byteのpageとpage内のlow byteへ分けて対象を選ぶ。
user continuation、aggregate portal accessor、global portal router、portal resumeを同じpage表へ入れる。
high-byte pageと、各page内のlow byteは連続していることを必須とし、破壊的countdownを使用する。
疎なdispatch表は内部ABIエラーとして拒否し、ID equality scanへ戻す経路は持たない。
公開CIRの論理IDとABI内の符号化PCは別であり、既存のregion用PC詰め直しとbit PCは疎な論理IDも扱える。
選択時に`PC`を0へclearし、bodyが書いた`NEXT_PC`を反復末尾で`PC`へmoveする。

```text
while current_context.ACTIVE != 0:
    (PC_LOW, PC_HIGH)に一致するcontinuationを選択
    PC = 0
    continuation bodyを実行
    terminatorが次のcontextとNEXT_PCを決定
    next_context.PC = move(next_context.NEXT_PC)
```

BFのtrampoline loopは反復ごとに異なる物理cellの`ACTIVE`を条件としてよい。call後は
callee `ACTIVE`、return後はcaller `ACTIVE`にデータポインタを置いてループ終端へ
到達する。pointer-relative array accessorを呼ぶ場合はarray portalの`ACTIVE`と`PC`へ
dispatch contextを一時的に移し、accessor後のresume continuationがframeの`ACTIVE`と
`PC`へ戻す。frameとarray portalは同じ16-field相対layoutを使う。

countdownは`PC`を破壊的に消費し、選択したcaseだけが共通のbranch flagを消費して実行される。
case bodyがcall、return、portalによって別contextへpointerを移した場合、移動先contextの`PC`と
branch flagは0でなければならない。これにより残りのcountdown caseを誤って実行しない。

現行frontendは密なcontinuation IDを割り当てるが、公開Continuation IRは任意のnonzero `u16` IDを
許す。このためbackendは疎な範囲へ巨大なcountdownを生成しない。

既定のregion emissionは、同じframe内のgoto/branch/loopを一つのdispatcher visit内で実行できる。
したがって上の擬似コードはdispatch境界の規約であり、各CIR continuationのたびに必ず外側loopを
回るという意味ではない。`--disable-region-emission`でこの最適化を無効にできる。

## Pointer position convention

ABI helperは開始・終了位置を明示する。

### Context-relative helper

現行`AbiEmitter`の`Location::Relative`と`FrameLayout::frame_offset`はcontext base `C`からの
offsetであり、frontier `F`からではない。ローカルアクセス、global往復、portal wrapperは
この基準でpointerを追跡する。global navigation helperの規約は次のとおりである。

```text
entry: pointer = current dispatch context base C
exit:  pointer = same context base C
```

### Trampoline boundary

```text
entry of loop iteration: pointer = current dispatch context ACTIVE
dispatcher entry:        pointer = current dispatch context base C
context-changing helper: pointer = next dispatch context base C
loop end:               pointer = next dispatch context ACTIVE
```

call、return、portalでcontextが変わるときは、emitterの相対位置の原点も移す。
通常のinstructionが一つ終わるごとに`C`や`F`まで移動する必要はなく、追跡した位置から次の操作へ進める。
汎用portal resumeは`VALUE_PORT`を回収してframe contextへ戻す。通常の動的globalは
共有accessor末尾のglobal選択表が回収・復帰を行い、site resumeは既にcaller contextで始まる。
globalの復帰にはanchorとfrontierのscanを使い、current-frame localでは既知のcontext間距離を使える。frontier相対の式が必要な場合は
`C = F - P * S`で変換する。

## 初期化と終了

program開始時、BFテープはすべて0であることを前提とする。

BFC sourceのentry pointはparameterなしの`void main()`である。ABI上では、そのactivationを
stackのrootとなるmain frameとして扱う。`main`はcallerを持たず、明示的にcallできない。

source-levelにはstatic global initializerを宣言順に実行し、その完了後に`main` activationを
開始する。backendはglobal initializer中のcall/return/`abort`にもdispatcher contextが必要なため、
将来のmain frame領域をbootstrap contextとして先に予約し、初期化continuationをそこで実行してよい。
このbootstrap phaseはsource-levelのmain activationではなく、main localを読み出せない。初期化が
完了すると同じ予約領域をroot main activationとして引き継ぐ。このoverlayはsourceから観測できない。

物理的な初期化順は次のとおりとする。

1. anchorが0であることを保つ。
2. root frame領域を予約し、bootstrap contextの`ACTIVE = 1`、`PC = global initializer entry`とする。
3. static global initializerを宣言順に実行し、global `aux`へ割り当てた値も初期化する。
4. 初期化命令列を終えた実行位置からsource `main`本体へ進み、同じ領域をmain activationとして扱う。
5. pointerをroot contextの`ACTIVE`へ置いたtrampolineを継続する。

program終了時はmain frameの`ACTIVE`を0にする。テープの他の値をclearする義務はない。

### Version 1 `abort`

正常な`Halt`はmain activationだけが生成する。`abort();`は任意のuser continuationから
`Terminator::Abort`へloweringし、次を行う。

```text
current_context.ACTIVE = 0
pointer = current_context.ACTIVE
```

trampoline loopの継続判定cellは反復ごとのcurrent contextにあるため、calleeの`ACTIVE`をclear
すればancestor frameへreturnせず、その場で外側のBF loopを終了できる。allocated frame、flag、
global、outbox、protocol cellをclearする義務はない。`Abort`はarray accessor内部には生成せず、
portalからuser continuationへ戻った後に実行する。

## エラーと未定義動作

少なくとも次をcompiler errorとする。

- static global領域、anchor、最低限のmain frameが30,000 cellsへ収まらない。
- 一つのfunction frameの静的サイズが利用可能テープ領域より大きい。
- continuation数が内部PC表現の上限を越える。
- compilerが有効なframe-relative配置を作れない。
- version 1 aggregateのflatten、field offset、stride、outbox size計算がoverflowする。
- version 1 aggregate payloadまたは必要なportal temporaryを含む静的配置・最低main frameが
  30,000-cell tapeへ収まらない。

少なくとも次を実行時未定義動作とする。

- 再帰またはcall深度によりfrontierがテープ右端を越える。
- 実行時添字による配列範囲外アクセス。
- version 1の多段projectionで、いずれかのindexが対応する次元の範囲を外れる。
- 生成BFまたは外部BFがanchor、stack flag、frame headerを破壊する。

debug loweringはguard flagやframe patternを検査して停止してよい。

## Continuation IR

compilerは、静的絶対位置を表す`CellId`とは別に、frame/static/aggregate storageを表す
Continuation IRを実装している。主要なaddressとvalue operandは次のとおりである。

```rust
enum Address {
    Frame(FrameSlot),
    Global(GlobalId),
    ArrayElement { array: ArrayRegion, index: usize },
    AbiValue,
}

enum ArrayRegion {
    Frame(FrameArrayId),
    Global(GlobalId),
    Outbox,
}

enum ValueOperand {
    Cell(Address),
    Array(ArrayRegion),
}
```

`Frame`は現在のactivationに属するscalar parameter、local、一時値を指す。`Global`は
static scalar、`ArrayElement`は定数添字の要素を指す。`AbiValue`はscalar call結果の
受け渡しに使用するcontext cellである。aggregateは`ArrayRegion`でstorage identityを保つ。
Continuationのbodyは`FrameInstruction`列であり、末尾に必ず1個のterminatorを持つ。

内部`FrameInstruction::Nonzero { src, dst, adjustment, true_value, false_value }`は、
`src.wrapping_add(adjustment) != 0`で二つの定数から選び、`dst`を上書きする。
入力と出力が別なら入力は保存し、同じ場合も判定には上書き前の値を使う。
Copy＋Branchによる真偽値化はCIRでこの命令へ正規化し、物理guardの選択や
last-use入力の消費はBF backendで行う。追加のABIセルは予約しない。
公開binary CIRは既存のBooleanize／Notを使い、opcodeの追加はない。

```rust
struct Continuation {
    id: ContinuationId,
    function: FunctionId,
    body: Vec<FrameInstruction>,
    terminator: Terminator,
}

enum Terminator {
    Goto {
        target: ContinuationId,
    },
    Branch {
        condition: Address,
        then_target: ContinuationId,
        else_target: ContinuationId,
    },
    Call {
        callee: FunctionId,
        arguments: Vec<ValueOperand>,
        return_to: ContinuationId,
    },
    Return {
        value: Option<ValueOperand>,
    },
    ArrayLoad {
        array: ArrayRegion,
        index: Address,
        destination: Address,
        return_to: ContinuationId,
    },
    ArrayStore {
        array: ArrayRegion,
        index: Address,
        value: Address,
        return_to: ContinuationId,
    },
    Abort,
    Halt,
}
```

typed HIRからのloweringがframe slotとcontinuation IDを割り当て、ABI backendが
`FunctionDescriptor`に基づくframe layout、call/return、dispatcher、物理BF pointer移動を
生成する。validatorは`void main()`、mainのcall禁止、frame/global/array範囲、callの
arityと型、outbox容量、continuation ownership、return型、portal successorなどを検査する。
配列引数はcalleeのframe arrayへcopyし、aggregate returnはcaller activation固有のoutboxへ
書き戻す。version 1では`ArrayRegion`と`ArrayLoad/Store`を前節の`AggregateRegion`、
`AggregateLoad/Store`へ一般化し、enumは`Cell`、struct/arrayはflattenしたcell数で検証する。
`Abort`は全functionで有効、`Halt`はmainだけで有効とする。

## Version 1適合条件

version 1実装は少なくとも次を`D = 16`で検証する。

- struct field、array-of-struct、struct内array、多次元arrayの定数projectionが同じlogical
  layoutへ解決される。
- dynamic offsetのlow byteが255から0へwrapするとhigh byteへcarryし、offset 255、256、
  chunk境界、payload最終cellを正しくload/storeする。
- 複数の動的indexを左から右に1回だけ評価し、RHS snapshot後にLHS indexを評価する。
- dynamic aggregate load/storeがprotocol、head、paddingをcopyせず、sourceとdestinationが同じ
  root内で重なる場合もsource-level value semanticsを保つ。
- zero-size aggregateの引数、return、代入がstorageを要求せず正常に完了する。
- embedded NULを含む文字列aggregateが末尾追加なしで宣言byte数どおり初期化される。
- 直接・相互再帰中の深いactivationから`Abort`するとcallerへ戻らずtrampolineを終了する。
- version 0の`cell[N]` programがversion 1 backendでも同じbinary outputを生成する。

<a id="実験的static-frame"></a>

## 固定global context

`AbiCodegenOptions::static_frames`は既定で有効である。
CLIの`--disable-static-frames`で従来の動的frame方式を選び、`--enable-static-frames`で戻せる。
旧`--experimental-static-frames`も有効化の互換aliasとして受理する。
[static_frames.rs](crates/bf-compiler/src/backend/codegen/static_frames.rs)が、globalへアクセスする
非再帰call graphのframeへ固定baseを割り当て、anchorより左へ予約する。
直接またはcallee経由でglobalへアクセスし、到達先に再帰call cycleがない関数を選び、
そのcallee群も固定配置する。再帰関数と再帰へ到達するcallerは動的chunk stackを使い続ける。

固定frameも`FrameLayout`のchunk、aggregate、outbox、context配置を使うが、activationの物理baseが
既知なのでglobalとの移動等に絶対位置を使える。固定callerと固定calleeの間は既知の距離で
移動し、共通拠点や動的stackへ戻らない。再帰のない閉じた関数群なので固定callerから動的calleeを
呼ぶ経路はない。動的callerから固定calleeへ渡すのは引数と復帰PCだけで、追加の動的frameは積まない。

returnはcalleeのcontextを起点としてcaller専用resumeを選び、callerのcontextへ直接配送する。
scalarはcalleeのABI Value、aggregateはcalleeごとの小さい固定return bufferに一時保持する。
void／aggregate returnのABI Valueは既知の0なので、搬送せずcaller側で直接clearする。
globalの返値は保存し、死ぬlocalの返値は消費できる。calleeのlocal／outbox／routeは返値の
materialize直後にreturn側でcleanupし、dispatcherに必要なcontextはresume側でcleanupする。
caller別resumeへ大きいframeのcleanupを複製しない。
callerのoutboxは返値幅の部分だけ上書きする。元のcalleeの違う共通resumeには別の配送gateを置く。
動的callerへの配送ではstack navigationを使い、固定callerへは定数距離で移動する。
以前の共通static inboxと、固定callerから動的calleeへのreturn-route flagは使わない。

nibble有効時、動的callerからのframe引数は二つのdigitで搬送する。liveな引数はdigitから
callerの元cellも復元し、重複引数は最後の読み取りまで保存する。scalar/aggregate返値も
cleanup済みのcallee route scratchで分解して動的callerへ配送し、callee側の返値は消費する。
routeを持たないcalleeでは既存static scratchを使う。
動的callerにあるglobal引数はglobal側のstatic scratchでcopyし、unitごとのstack往復を避ける。
固定context内では選択式の直接比較も使い、予約したguardでoperand搬送を省く。

portalのaccessorは関数ごとに複製しない。固定callerはsiteのresume PCを自身のrouteに保持する。
関数・global・load/store種別の組ごとに共有return continuationを置き、accessorはportal上の
このcontinuationへ戻る。共有returnがportalをcleanupし、loadの結果を所属関数のABI Valueへ
配送してから、routeのresume PCをcallerのNEXT_PCへ消費moveする。storeでは値を配送しない。
site別resumeはcaller contextで実行し、Valueから宛先への局所配送・batchのoffset更新だけを行う。
activationのReturnPcは保持する。

同じ組のleaf requestが二つ以上ある場合は、往路も専用request continuationで共有する。
単一leafの往路はinlineに残して余分なdispatchを避ける。aggregate batchはleaf数で数える。
いずれもoffsetとpayloadの3 byteだけを搬送し、既知のaccessor／共有return PCはportal側で
直接設定する。request/returnの隠しIDとcall return gateが合計で収まらない場合は、汎用portalへ戻す。
動的callerのglobal portalには
既存の復帰PC保持経路を残す。混在時はそれぞれの復帰方式の共有accessorを生成する。
内部storageは大きいglobal aggregateの後、小さいglobal aggregate・scalar globals・remote-copy
scratchの前に入る。後者をanchorの隣に保ち、動的callerからの距離を増やさない。
固定contextはcallee順で配置し、frame＋private return bufferを一つの区間として、その開始位置を
`max(end(callee))`にする。親子とすべての祖先・子孫は重ならず、同時に生きない兄弟や
独立した呼出し経路は同じstorageを使う。総予約幅は各frameの和ではなく、call pathの最大幅になる。
選択された関数群が閉じていて再帰がなく、子関数から動的callerへ再入しないことが前提である。
寿命によるcopy消費と比較guardによる分岐copy省略も、このoptionで無効にしない。

したがって固定contextには「すべてのframeがanchorの右」「すべてのcall/returnが隣接frameとの転送」
という動的frame方式の説明は適用しない。sourceの値渡し・再帰・aggregate returnの意味と、
portalごとのpayload配置は保つ。selfhost backendのuniform frame方式を選ぶoptionではない。
Anchor16とも併用できる。標準テープの固定領域／main frame容量が不足する場合は、
元のlayoutから全関数を動的frameとして再生成する。hidden ID予算不足の場合はまず汎用portalへ戻し、
それでも収まらなければ全関数を動的frameとして再生成する。
動的方式でも収まらない場合は従来の容量エラーを返す。`--unlimited-tape`ではテープ容量によるfallbackを行わない。
2026-10-09の通常ABIとの反復測定でnative実時間の改善を確認し、既定ONへ変更した。
nibble・直接比較・Anchor16は引き続き既定OFFで、入力により生成量とRLE/nativeの順位は異なる。
採用条件と実測は[既定化の評価](optimize_logs/GLOBAL_CONTEXT_DEFAULT_EVALUATION_20261009.md)を参照。
2026-10-08の再実装と評価は[global context実験](optimize_logs/GLOBAL_CONTEXT_STATIC_FRAMES_EVALUATION_20261008.md)。
生成量の削減比較は[固定contextの生成量評価](optimize_logs/GLOBAL_CONTEXT_SIZE_EVALUATION_20261008.md)。
配置・storage共有の追加評価は[固定context配置の評価](optimize_logs/GLOBAL_CONTEXT_LAYOUT_EVALUATION_20261008.md)。
request/returnの共有とdispatch追加費用は[共有portal評価](optimize_logs/GLOBAL_CONTEXT_SHARED_PORTAL_EVALUATION_20261008.md)。

## 実装との照合

配置の基本回帰は`frame_layout.rs`と`static_layout.rs`のunit test、call/returnとglobal routerを
含む生成BFの回帰は`backend/codegen/tests.rs`にある。上の数式の対象はlayoutに残ったstorageであり、
IR上でscalar化・inline化・slot再利用されたsource変数に独立の領域が必ず残るという意味ではない。


## Rust既定bit-PCのfrontier規約（2026-10-12）

Rust BF backendはbit-PCを既定とし、通常関数の独立ABI context chunkを確保しない。
`--disable-bit-pc`で従来byte-PCへ戻せる。`--enable-bit-pc`と旧`--experimental-bit-pc`は有効化指定。
本体の原点はfirst free head `F`。bottomにはprivate dispatch entry数に必要なresume bits
（最大16bit）、直後に常時zero 1 cell、残りdata lanesにはlocal/internal temporaryを置く。
13bitなら`head | resume[13] | zero | local[2]`が1 chunk、16bitなら次chunkへzeroとlocalを置く。
chunk幅はflag＋16 data cellsのままで、headはlogical cellとして使わない。

next PCは`F`に書いてhead=1にし、dispatcherはそのheadとbitsをconsumeして本体を実行する。
headは最初のelse flagにも共用する。論理的な受渡flagはpacket直後のfree headで、
古いtree/regionの括弧はoutgoing packet右のzero windowで閉じ、共通tailでpacket headへ合わせる。
callはcallerの`F`をcallee saved resumeとして使い、returnはlocalsをclearしてそのpacketを露出する。
動的returnにresume PC copyは不要。固定calleeはcaller別gateへ向けfree packetへPCを搬送する。
Halt/Abortはfree head=0で終了する。返値は前段で統合した右詰め共通outboxを使う。

通常の比較・Restore・region selectorはconsume済みcurrent packetの短命セルを使う。
引数copyのRestoreだけはfuture callee packetへ置き、resume paddingのparameterと重ねない。
portal metadata/page/payloadのlayoutは別protocolとして維持し、temporary headerを積む。
global portalの応答は消費済みroute Value lane、local portalの応答は関数のtemporaryへ渡す。
Anchor navigationはordinary `F`とtemporary portal headerの原点を区別する。

byte-PCは明示選択の互換経路として保持する。selfhost BF backendのABIは変更しない。
`BFC_EVAL_FRONTIER_ABI=0`で旧context版を比較できる。
[必要幅resume packing・frontier実装の評価](optimize_logs/RUST_BIT_PC_FRONTIER_ABI_EVALUATION_20261012.md)。

### 通常frameのpadding共有（2026-11-01）

通常frontier frameでも、静的アクセスだけのlocal aggregateは個別chunkへ切り上げず、
resume bits＋zero＋scalarの後ろの空きdata lanes、次にscalar/outboxの共通領域へfieldを配置する。
fieldごとの位置はコンパイル時に確定し、allocation headをデータには使わない。
複数pageの動的local領域、legacy bulk load/storeの領域、accessorのwire bufferは
従来の整列配置を維持する。aggregateは物理的な連続領域とは限らなくなる。
直接比較optionの非破壊predicateが使う小aggregateには、payloadと等距離のflag/zeroを明示的に確保し、
三つのbankが一つのdata chunk内に収まるよう配置する。

left stackで旧global portalが残らない場合、nibble搬送の9セルscratchはconsume済みcurrent
PC packetの`F+8..F+16`を借りる。通常命令scratchの`F+5..F+7`と分離し、
PC書込前にzeroへ戻るため、専用の常設route chunkを確保しない。
dispatchを跨ぐoffset/value/resume情報を使う旧global portalは従来routeを維持する。
returnではscalar/outboxの未使用末尾paddingをclearしない。aligned aggregate内部のpaddingは
selectorやmarkerに使えるため従来どおりcleanupする。uniformの選択・既定chunk幅16は変更しない。
[実装・測定](optimize_logs/RUST_FRAME_PACKING_EVALUATION_20261101.md)。

同日の追加変更で、1page（256セル以内）のlocal scalar accessorもcountdown各caseから
fieldの実配置へ直接移動する。virtual baseのセルを読んだり書いたりしないため、
payloadをresume余白とscalar領域へ分散配置できる。専用chunkを減らせる場合だけ適用し、
Scanでpageを探す複数page経路とlegacy headerは整列を維持する。
またleft stackでresumeが1chunk、route／aligned aggregate／残余scalar領域がなく、
resume bits＋zero＋local/guard＋返値が一つのdata領域へ収まる場合、右詰めoutboxも同じchunkへ置く。
outboxのframe原点からのoffsetは変えず、専用outbox chunkだけを省く。
共有した返値laneもresume localと同様にreturn cleanupへ含める。
[outbox共有・local selector配置の評価](optimize_logs/RUST_RESUME_OUTBOX_AND_LOCAL_ARRAY_PACKING_EVALUATION_20261101.md)。

通常scalarをresume余白へ配置した後、残るdata lanesには比較用の
`zero | value | flag | zero` bankも4セル単位で置く。bankはallocation headを跨がない。
復帰PC・予約zero・aggregate・outboxと重ならないよう、resumeの使用末尾とcleanup範囲には
valueだけでなく前後のguardも含める。自己入力のD16/13bitでは余白2セルのため従来BFと同一で、
主に幅24以上のframeを縮小する。直接比較optionの有効条件や返値offsetは変更しない。
[比較bankのresume配置](optimize_logs/RUST_RESUME_COMPARE_BANK_PACKING_EVALUATION_20261101.md)。

共有global poolの添字・範囲検査scratchは、生成した本体・base加算・offset更新resume・
有効性分岐が実際に参照するFrameSlot上限までを関数ごとに予約する。
元のslot番号を保ち、requestごとの最大値を共有する。一律8slotの加算はしない。
添字を直接forwardできる経路では追加予約が不要になる。
[arena_cell_readの実配置とscratch予約](optimize_logs/RUST_ARENA_CELL_FRAME_AUDIT_EVALUATION_20261101.md)。

frontierの比較bankは、同一data chunk内で隣接する場合に境界zeroを共有できる。
`zero | valueA | flagA | zero | valueB | flagB | zero`となり、2bankは8→7セル、
連続5bankは20→16セルになる。値とflagは共有しない。
resume側では通常scalarがなく予約zeroと連続する場合、そのzeroもleading guardに使える。
allocation headを跨ぐ場合や間に通常変数が入る場合は共有しない。
zero同士だけのaliasを許し、named data・flag・PC bits・outboxとは分離する。
この配置は直接比較option内でuniformにも適用する。byte/context ABIの従来配置は維持する。
[共有zero配置と実行評価](optimize_logs/RUST_SHARED_COMPARE_ZERO_EVALUATION_20261101.md)。

### portal exchangeと共有操作selector（2026-10-12）

Rust内部CIRの`AggregateExchange { region, offset, source, destination, return_to }`は、
16bit論理offsetで選んだ1セルへsourceの値を書き、旧payloadをdestinationへ返す。
offset／source／旧payloadを先に読む。出力先がpayloadと重なる場合は最後のdestination書き込みが優先する。
sourceとdestinationは同じセルでもよい。sourceが0ならtakeで、専用命令は持たない。
sourceが別セルで生存している場合は保存し、同一のscalarセルへ旧値を返す場合は入力を消費できる。

bit-PCの共有portalはload／store／exchangeでpage・payload selectorを共有する。
操作が混在するgroupだけ0=read／1=write／2=exchangeを使う。origin treeを閉じるまでは
Scratch3へ置き、閉じてからPcHighへ移す。pageへの往路でPcHighを搬送し、leafで消費して0へ戻す。
復路は従来のorigin別処理で、exchangeではValueを往路・復路の両方で運ぶ。
単一操作groupは定数特殊化し、read/writeだけのgroupにはexchange用の分岐を出さない。
originは128個ごとに分け、各表現の6個のgateを超えた分は既存bound accessor経路を使う。
普通の関数のfrontier ABIとportalの16-cell header幅は変えない。

byte-PC／bound accessorも同じpayload生成helperを通し、操作が既知なので判定を特殊化する。
通常readは2-target transfer＋復元、writeはclear＋transfer、同一mailboxのexchangeは
payload→scratch、mailbox→payload、scratch→mailboxの3破壊transferとなる。
言語構文と公開BFCIR binary opcodeは追加せず、既存のimport経路も従来のload/storeを受け取る。
[実装・検証・命令コスト](optimize_logs/RUST_PORTAL_EXCHANGE_EVALUATION_20261012.md)。

## 選択式selfhost型uniform frame（2026-10-31）

`--enable-uniform-frames`／`AbiCodegenOptions::uniform_frames`は、通常関数を
selfhost型のpersistent activationへ置く比較用の実験経路である。既定OFF。
left stack・bit-PC・共有global poolを選び、static frames・region emissionを無効にする。
前段のCIR最適化・CIR inlineは変更しない。`--stack-kib`、nibble、直接比較、Anchor16は使用できる。

全関数に共通の幅`W`を使う。`M`はscalar guardとflat aggregateを含む最大local幅、
`O`は共通返値buffer幅、`b`はprivate dispatch codeに必要なbit数である。

```text
左に成長するstack。各領域のdata offsetは右向き。
F = B-W: free packet/scratch
B: head=1 | saved resume[b] | zero | locals[M] | outbox[O]
            +1..b            b+1    b+2

W = max(b+2+M+O, 96, local access snapshotの必要幅)
```

scalar slotとaggregateは連続配置し、内部に16-cellごとのflagを挟まない。
最大幅は256に制限しない。比較scratchはF+1以降、nibble routeはF+17以降、
local動的accessのsnapshotはF+48以降を一時利用する。常設のroute chunkは持たない。
snapshot・dispatchのzero landingが隣のlive frameへ侵入しないようWを決める。

gotoはFへnext PCを書く。callはFをchildのsaved resume/headへ変え、childのFへentry PCを書き、
引数をchild localへ直接搬送する。引数copyのRestoreはfuture saved resumeの先頭bitを借りる。
returnはcallerの共通outboxへ返値を送り、calleeが所有するlocal・guard・返値bufferだけをclearし、
saved resume/headを次のdispatch packetとして露出する。未使用paddingを全幅clearしない。
dispatcherはincoming packetを消費してBへ移動し、古いtreeの括弧をoutgoing packet+17の
zero windowで閉じる。これはWから独立している。

globalのpage/header/payloadは既存wide portalの16-cell wire配置を維持する。
wide accessor自体のcall frameにはuniform方式を使うが、resolver内部の座標は通常関数と区別する。
local動的accessはsnapshot付きの関数内countdown selectorで処理する。大きいlocal配列や
多数のaccess siteではその展開費用が増えるため、既定への置換ではない。

初回実装時の同一compiler入力でW116・13bitとなり、anchor OFFの既存D16比RLEは通常−47.69%、
nibble−27.57%、nibble＋直接比較−33.52%。展開BFはそれぞれ＋21.43%、＋13.08%、＋9.39%。
この初回測定では既存anchor併用版／selfhostにはRLE・展開BFで劣った。
[実装・同一入力比較](optimize_logs/RUST_UNIFORM_FRAME_EVALUATION_20261031.md)。

2026-11-01以降、uniformと通常frameのnibble有効時のwide要求では、sourceとroute scratchが256セル以内なら
sourceで直接countdownし、追加のbyte bridgeを省く。展開を共有するindex／store payloadのhelperだけに適用する。
通常global copyの32セル判定は維持する。同一入力のuniform＋nibble＋比較は623.23→599.07億RLE、
展開BF＋1.23%。[調整と従来stackとの比較](optimize_logs/RUST_UNIFORM_STACK_GAP_EVALUATION_20261101.md)。
通常D16も578.89→576.72億RLEとなる。stackのdata幅16〜256を比較した結果は
[frame幅の比較](optimize_logs/RUST_FRAME_WIDTH_SWEEP_EVALUATION_20261101.md)を参照。

`--enable-anchor-bank`との併用では、従来と同じ16本のanchor・phase guide・breadcrumbを
activation幅`W`で配置する。粗いScanは16 activation、すなわち`16W`セルを飛ばす。
W116なら往路`[>1856]`／復路`[<1856]`で、4＋4のphase guideにより元のactivationへ戻る。
通常D16の16 chunk／272セルScanは変わらない。anchorは既定OFF、stackの予約容量とWも変えない。
[実装と同一入力比較](optimize_logs/RUST_UNIFORM_ANCHOR16_EVALUATION_20261101.md)。

### 定数境界のbit tree（2026-10-31）

nibble有効の動的frontier frameでは、`Set(right, 定数)`直後の`SubWithBorrow`を
bit分解＋定数境界treeへ落とす。対象は直接配置されたFrame scalarで、fixed contextや
borrowed bindingは従来の生成を使う。通常D16とuniformの両方で使い、追加の常設cellは予約しない。

消費済みfree packetの1..8にbits、9にtree/table flag、10にbyte counterを借りる。
counterは6＋2方式で分解する。判定が確定した枝は残るbitsの比較を省くが、
各bitを消費する際に重みを差分へ加え、wrapping differenceも同時に完成させる。
入力2セルの消費、differenceの後にborrowを書く順序、入出力のaliasを維持し、
終わりにscratchはzeroとなる。公開CIR・VMの意味やportal wireは変更しない。
native時間との交換条件があるため、既存nibble flag内の選択とする。
[実装・段階別評価](optimize_logs/RUST_BTREE_BOUNDS_EVALUATION_20261031.md)。

### 既知zeroによるcleanup省略（2026-11-02）

BF後段では、終了したloopの条件セルが0であることを使い、移動を挟む重複clear等を除く。
初期tapeの値は仮定しない。動くloop後は座標をリセットし、loop内は全反復で不変なzeroだけを引き継ぐ。
局所の書込み／guard解析には128ノードの上限を設ける。
back edgeでzeroを再確立するcellは最大4回の降下解析で確認し、未収束時は書き換えないcellだけを使う。
guardを必ず消費する一回限りのloopでは、書込み先であっても入口のzero事実を使える。
ABIのprogram初期化部分だけはfresh tapeを前提にclear直後の非zero設定を簡略化する。
重複書込み後のclearを残し、通常BF断片の最適化にはこの初期値の仮定を持ち込まない。
[小さい入力のclear削減と自己入力評価](optimize_logs/RUST_LOOP_ZERO_CLEARS_EVALUATION_20261102.md)。

続いてBF後段の既知値をbyte定数へ広げ、linear transferの回数と加算後の値を静的に追跡する。
transfer loopはそのまま出し、終了後の事実だけ後続の不要loop／clear除去に使う。
balanced loop内で0へ戻ったscratchも、zero回実行の経路で0だった場合は終了後へ引き継ぐ。
入口が既知nonzeroなら終了反復でのzeroだけでよい。証明は引き続き128ノード以内とする。
[定数transfer置換との比較・自己入力評価](optimize_logs/RUST_BF_TRANSFER_FACTS_EVALUATION_20261102.md)。

### 構造化whileの条件用copy省略（2026-11-03）

local scalarの同じ`Nonzero(src, adjustment)`がLoop直前とbody末尾にあり、
true=1／false=0の同じguardへ書く場合、`src + adjustment`を直接Loopのguardにする。
bodyの先頭とLoopの出口でsrcのbiasを戻すため、bodyや後続がsrcを読んでも元の値となる。
元のBoolean guardをbodyが読む場合は入口で1を設定し、出口は常に0へ戻す。
srcとguardのalias、globalやfield、反転判定、不一致の再判定は変換しない。
既存Nonzero正規化の一部であり、ABI配置・dispatcher・公開wire形式は変えない。
[小さい入力と自己入力の比較](optimize_logs/RUST_DIRECT_WHILE_GUARD_EVALUATION_20261103.md)。

通常dynamic left frontierのReturnでは、original CIRを使ってfresh activationの初期zeroから
may-be-nonzeroなlocalを解析し、0と証明したscalar／fieldだけdata cleanupから除く。
引数はunknown、合流はdirty集合の和、Loopはback edge込みの固定点とする。
scalar全体、256cell以下のlocal aggregateの全field、大きいaggregateの静的参照fieldを追跡する。
未追跡fieldやABI scratch、head／resume PC等には従来の規則を使う。
返値copyの省略時は省略前のbody prefixから証明し、そのbodyが後段でも一致する場合だけ使う。
private portal関数・fixed／region／uniform・実験用borrowed bindingは対象外。
これまでのzero allocation不変条件を保ち、frameの大きさと返値規約は変えない。
[検証と実測](optimize_logs/RUST_KNOWN_ZERO_CLEAR_EVALUATION_20261102.md)。

global poolのslice範囲検査もbank→page→slotの順で短絡する。上位で大小が確定したら
下位の比較は行わず、上位が一致した場合だけ次のbyteを調べる。常時validの部分木と
zeroとの比較は生成時に簡略化する。この順序変更はnibble OFFにも適用する。
pool baseを加える前に要求span全体の範囲を確認し、従来の範囲外read=zero／write無効果を保つ。

### 共有pool範囲検査の選択（2026-10-31）

`--disable-pool-bounds-checks`／`AbiCodegenOptions { pool_bounds_checks: false, .. }`は、
backendがglobal pool化で追加するsliceの動的範囲検査を省く。
既定はtrue、`--enable-pool-bounds-checks`で明示的に有効化できる。
left stack＋共有pool、およびuniformのsource／公開CIR入力で使用する。
同じoptionを繰り返した場合は最後の指定を使う。

OFFの前提は `logical_offset + requested_cells <= original_region_cells`。
読み書きのspan全体が元の領域内に収まる必要があり、範囲外は生成BF上の未定義動作となる。
隣のpool objectを触らない保証やzero-read/no-writeの保証はない。
添字のsnapshot、pool baseの加算、page/bank跨ぎのcarryとデータ搬送は維持する。
selectorに必要な分岐・移動を一律除去するflagではない。

これはBF backendのoptionであり、CIRの型・配置検証やCIR VMは従来の検査を使う。
`--run-ir`への併用指定はerrorとする。自己入力のuniform＋nibble＋直接比較で
800.16→780.82億RLE（−2.42%）、既定ONのBFは従来とbyte一致。
[検証・測定](optimize_logs/RUST_POOL_BOUNDS_FLAG_EVALUATION_20261031.md)。
