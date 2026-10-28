# BFC Brainfuck ABI — selfhost backend

この文書は、`selfhost/stage2/compiler/`のBFC製backendが直接生成するBFの現行仕様である。
共通する値の意味と実行モデルは[ABI.md](ABI.md)、Rust製backendの配置は[ABI-rust.md](ABI-rust.md)を参照。
旧文書のRust ABI version 0 / 1とは別の物理配置を使用する。

`main`、`compressed`、`profile` entryは同じ配置を使う。BFの圧縮形式やprofile markerは配置を変えない。
ソース連結時の`--enable-nibble-transfer`は、anchor手前に共有scratchを7 cell追加する。
logical global address、frame幅、PC、CIRは変更しない。既定ではscratchを追加しない。
`cir` entryはこのBF backendを通らず、Rust `--cir-input`へ渡した後のBFにはRust ABIが適用される。
BFC製コンパイラをRustの`--run-ir`で実行する場合も、直接生成するBFには本仕様が適用される。

既定は[bit PC版](#選択式bit-pc-dispatcher)と[有限左向きstack](#有限左向きstackと二つのglobal-pool)。
以下の16-cell header／右向きstack／byte PCの説明は、`--disable-bit-dispatch`で選べる互換構成の基準である。
`--disable-left-stack`はbit-PCを保って右向きstackへ切り替える。
bit版の通常frameは復帰PC＋zeroへ詰め、portal headerは別に拡張する。
byte/bitの実装は`10_dispatch_bytes.bfc`／`10_dispatch_bits.bfc`の一方だけを連結する。
`cir` entryはどちらも含まない。bit-PC自体は公開CIRの形式を変更しない。

主な実装箇所は次のとおり。

- [08_semantic.bfc](selfhost/stage2/compiler/08_semantic.bfc): 型layout、logical global base、parameter/local slot。
- [09_continuation_ir.bfc](selfhost/stage2/compiler/09_continuation_ir.bfc): temporary、引数snapshot、call/return、global initializer。
- [10_abi_codegen.bfc](selfhost/stage2/compiler/10_abi_codegen.bfc): uniform frame、header、dispatch、call/return、inline array access。
- [10_dispatch_bytes.bfc](selfhost/stage2/compiler/10_dispatch_bytes.bfc): 互換byte PCの配置・設定・countdown。
- [10_dispatch_bits.bfc](selfhost/stage2/compiler/10_dispatch_bits.bfc): 既定bit PCの配置・設定・bit tree。
- [10_portal_codegen.bfc](selfhost/stage2/compiler/10_portal_codegen.bfc): global page配置、共有accessor、request/resume。

## Uniform frame

`calculate_stage8_frame_size`は、lowering済みの全関数から一つのframe幅を決める。
`slots(f)`にはparameter、local、scalar/aggregate temporaryを含み、headerとoutboxは含めない。

```text
M = max(slots(f))                         // 全関数の最大slot数
O = max(aggregate return cells(f))        // aggregateを返す関数がなければ0
stage8_outbox_base  = M                   // data領域内のlogical slot
stage8_outbox_cells = O
W = stage8_frame_cells = 16 + M + O

physical_frame_slot(q) = 16 + q
```

`W <= 255`、すなわち`M + O <= 239`でなければcompile errorとする。
`M`と`O`は別々に全関数から最大値を取る。ある関数がaggregateを返すcalleeを持たなくても、
program全体の`O`が非ゼロなら、その関数のactivationにも同じoutboxを予約する。
同様に、slotの少ない関数にも`M` cellのdata領域を予約する。

frame baseを`B`とすると配置は次のとおり。

```text
B                B+16                 B+16+M             B+W
| header[16]     | data[M]             | outbox[O]        | next frame
  ACTIVE at B      slot q at B+16+q      leaf i at B+16+M+i
```

配列・structは通常のdata slotに連続してflattenする。local aggregate専用のhead、portal prefix、
chunk paddingはない。Rust側の`D = 16`、`S = 17`をこの配置へ適用してはならない。
`FRAME_DATA_BASE = 16`はheaderの長さであり、frame幅やchunk幅ではない。

## Frame header

offsetはheadの次のcellからではなく、frame baseそのものから数える。

| Offset | 定数名 | 用途 |
| --- | --- | --- |
| 0 | `FRAME_ACTIVE` | trampoline継続判定とactivation使用中flag |
| 1 | `FRAME_PC_LOW` | 現在のdispatch code low byte |
| 2 | `FRAME_PC_HIGH` | 現在のdispatch code high byte |
| 3 | `FRAME_NEXT_PC_LOW` | 次のdispatch code low byte |
| 4 | `FRAME_NEXT_PC_HIGH` | 次のdispatch code high byte |
| 5 | `FRAME_RETURN_PC_LOW` | caller/site resume code low byte |
| 6 | `FRAME_RETURN_PC_HIGH` | caller/site resume code high byte |
| 7 | `FRAME_VALUE` | scalar return、byte搬送 |
| 8 | `FRAME_CONDITION` | 条件評価scratch |
| 9 | `FRAME_RESTORE` | copy時の復元scratch |
| 10 | `FRAME_BRANCH` | countdown caseの選択flag |
| 11..14 | `FRAME_SCRATCH_0..3` | 演算・offset・配列accessのscratch |
| 15 | 対応する`FRAME_*`定数なし | nibble要求搬送のhigh digit、global portalでは復路counter |

headerへparameter/localを割り当てない。portalでは同じ16-cell contextを使い、work cellを
要求packet用に読み替える。`VALUE`やscratch全体がすべてのinstruction境界で0になるという規約はない。
各helperが必要なcellを初期化し、liveなPC、戻り先、local値を保つ。

## Globalの論理配置と物理配置

`stage7_static_cells = G`をglobal payloadの総cell数とする。
`N = 7`（`NIBBLE_BF_TRANSFER = 1`）、それ以外は`N = 0`を共有scratch幅とする。
各globalには24-bitのlogical baseを
割り当て、paddingなしでpayloadを詰める。型のflatten順序は[共通規約](ABI.md#共通する値の意味)に従う。

現行の`layout_global_group`は低addressから次の順にbaseを割り当てる。

1. 16 cellを超えるaggregateのうち、サイズが`MAX_NAME`と等しくないものを宣言順。
2. サイズが`MAX_NAME`（現在64 cell）のaggregateを宣言順。
3. 16 cell以下のaggregateを宣言の逆順。
4. scalar globalを宣言順。

2はtoken buffer等をanchor寄りへ置くための、サイズに基づく分類である。
Rustの大きいaggregateを逆宣言順にする配置とは一致しない。global initializerの評価順序は
この並べ替えによらず宣言順のままである。

### 共有portalが不要なprogram

`stage12_portals == 0`なら、logical addressがそのままphysical addressになる。

```text
physical_global(a) = a
physical_static_cells() = G + N
```

大きなglobalが宣言されていても、共有portalが必要な動的accessがなければprefixを挿入しない。

### 共有portalを使うprogram

`prepare_array_portals`は、global動的accessの対象regionが256 cell以上なら、そのinstructionを
共有accessorへの要求とresumeに分割する。操作はload/store/add/subtractの4種類である。
対象regionの長さは1〜65,535 cellの表現範囲内でなければならない。

このようなaccessが一つでもあると`stage12_portals = 1`になり、scalarも含むglobal論理空間全体を
256-cell pageに区切り、各pageの前に16-cell headerを置く。
regionごとに専用prefixを挿入するのではなく、複数のglobalが同じpageを共有できる。

```text
page(a)                 = floor(a / 256)
physical_page_origin(a) = page(a) * 272
physical_global(a)      = page(a) * 272 + 16 + (a mod 256)
physical_static_cells() = ceil(G / 256) * 272 + N

| header[16] | global payload[0..255] |
| header[16] | global payload[256..511] | ...
```

最後のpageも256 payload cell分を確保する。宣言されたpayloadを越える部分はpaddingである。
定数global accessや255 cell以下のinline accessも同じ変換を使うので、動的accessと同じcellを参照する。
aggregate baseがpage境界に一致する必要はなく、配列の途中やstructのfield境界にpage headerが入り得る。

### 3セルload/storeの共有要求

BF backendは256セル以上のglobal regionへの3セルaggregate load/storeを、専用の共有accessor一回へまとめる。
`load`／`store` intrinsicと通常の3セルaggregate読出し／書込みに適用する。scalar操作の4 accessorに
必要なtriple-read／triple-write accessorだけを追加し、添字の準備・page/slot選択・dispatch/復帰を共有する。

この要求があるprogramだけ、各pageの既存header末尾へ3セルの共通bufferを追加する。
loadは返値用、storeは書込み値の往路用に使い、両方あってもbufferを追加しない。
byte-PCはheader19、bit-PCは67（最大13bit）または131（14〜16bit）。通常activationの幅は増やさない。
上のphysical式では16をheader幅C、272を256+Cへ置き換える。bufferは両PC packetとzero windowの外にある。
選択したpayload先頭から3セルを保存copyし、pageをまたぐ場合は次pageのheaderを飛び越す。
帰路は3セルのbufferをbase pageへ搬送し、site resumeがcallerの連続したlocalへ返す。
storeはcallerで値をsnapshotし、nibble flagに従って3セルを搬送する。page間の往路でbufferを運び、
選択した3セルをclear＋transferで上書きする。storeの帰路に値の搬送はない。
無効な開始位置／spanではloadは3セルともzero、storeは変更なしとするが、source-levelの動的範囲内保証は必要である。

public binary CIRは新opcodeを追加せず、3回のscalar要求へ展開する。小さいregionと他の幅も
既存のscalar展開を維持する。arenaの3セルgetter/setterはbankを一度選び、bank末尾の2箇所だけ
従来の1セルread/write＋advanceへ分割して、次のbankや最終bankの失敗を扱う。

## Anchorとactivation stack

`H = physical_static_cells()`をzero anchorの位置とする。root frameは`H + W`から始まる。

```text
static globals | H: zero region[W] | root frame[W] | callee[W] | ... | free frame
                 anchor=0           ACTIVE=1       ACTIVE=1          ACTIVE=0
```

`[H, H+W)`は0のままの領域で、最初のcellをanchorとして使う。Rustの17-cell anchor chunkや
anchor scratchとは異なる。depth 0をrootとすると、activationのbaseは次の式になる。

```text
B(depth) = H + (depth + 1) * W
caller base = B - W
callee base = B + W
```

使用中の全activationは、現在実行されていないcallerも含めて`ACTIVE = 1`を保つ。
anchorと最初の未使用frameの`ACTIVE`は0である。globalへの移動は`W` strideの走査で行う。

```text
current -> anchor:
    pointer = current frame base
    while *pointer != 0: pointer -= W

anchor -> current:
    pointer = H + W
    while *pointer != 0: pointer += W
    pointer -= W
```

右走査は最初の未使用frameで止まってから1 frame戻る。そのためhelperが返るのはcurrent frame baseであり、
Rust文書でいうfrontier headそのものではない。
anchorからglobalへの距離は`H - physical_global(a)`で、24-bitの`WideValue`で計算する。
使用中flagとanchorはglobal往復で変更しない。

### 選択式nibble搬送

`NIBBLE_BF_TRANSFER = 1`なら`[H-7,H)`を共有scratchとして予約し、global→frameのcopyに使う。
global byteを消費しながら、固定距離移動でscratchの下位4bitをincrementして上位nibbleへcarryする。
中間byte bufferと、それを使う追加の移動template/loopは出力しない。
二つのdigitからglobalの元値とframeのdestinationを復元する間だけstackを走査する。
scratchはhelper境界で全cellが0、source globalは保存される。
この操作はuser functionを呼ばず、別のglobal/portal操作とinterleaveしない。

共有portal要求ではpayloadとoffset low byte、17ページ以上の領域ではoffset high byteの搬送も分解する。
16ページ以下の有効なhighは0..15なのでbyte搬送を維持する。validityをstageした後で
使い終えたcaller headerの9、11..15をscratchにする。低nibbleを11、高nibbleを15へ作り、
搬送後は全scratchが0、元のsource byteも消費される。
PC・戻り先・dispatcherのBranchを保存し、portal側に既にstage済みのvalidity/carry/payloadも保持する。
highはpayloadの後、base carryの計算前に同じscratchを利用し、portal field 12/13へ2桁を
再合成せずに搬送する。復路用の14/15はcallerから搬送せず、page選択後に定数設定する。
16ページ以下ではhighを12へ直接搬送する。小さいvalidity/carryはbyte搬送のままとし、
base carryだけはfield 11へ置き、accessorで12へ加算する。
loadのresumeでは、使い終えたpage headerの9、11..15でpayloadを直接分解し、元のportal fieldを消費してcallerへ届ける。
anchor scratchへのbyte搬送を挟まず、ACTIVE・PC・Branchを保つ。
accessor内ではslot byteを分解してNEXT_PCの3/4を2桁用に借り、page間もそのまま運ぶ。
page内の要素選択は16 group×16 caseのcountdownで、3/4を消費してからNEXT_PCへ復帰codeを設定する。
page間payload値そのものと、frame間の引数・戻り値搬送はこのflagの対象外。

## Callとreturn

call前に引数を左から右へ評価する。global、計算結果、動的placeはcaller temporaryへsnapshotする。
アドレスを取れない静的local placeは後続の引数評価や別関数から変更できないため、元のlocalを
引数sourceとして保持する。scalar、field、定数index、aggregateのいずれも対象となる。
内部CALL_ARGUMENTのA_SLOT=1がこの保存対象を表す。`emit_call_terminator`は次を行う。

```text
callee base = caller base + W
# free callee frame is already zero
callee.ACTIVE = 1
callee.NEXT_PC = callee entry
callee.RETURN_PC = caller resume
move owned argument leaves / copy live local leaves to callee parameter slots
pointer = callee base
```

引数転送は隣のframeへの定数距離copyであり、この途中にuser functionやglobal scanを挟まない。
各cell間はframe先頭へ迂回せず直接移動する。byte-sizedのoffset同士でもframeをまたぐ距離は
255を超え得るため、生成器では同方向の二つの移動として出力する。
所有temporaryはmoveし、live localはcalleeとcallerのRESTOREへ同時転送してから元セルへ復元する。
local→temporary→calleeの中継は作らない。重複引数もそれぞれ元値を保持する。
ただし直接の`return f(...)`では、全引数評価後に最後のlocal引数だけを消費moveする。
それ以前の引数は保存するため、同じlocalや重なるaggregateを複数回渡す場合も古い値を保てる。
公開CIRのCallは元々引数を保存するためsourceを直接記録でき、wire形式の追加は不要。
returnが使用領域を消し、未使用paddingは最初からzeroを保つので、call前の全frame clearは省略する。

`emit_return_terminator`は戻り値の種類に応じて次の処理を行う。

- scalar: 結果のlocal/temporaryからcallerの`VALUE`へ直接moveする。
- void: 返値を搬送しない。
- aggregate: 各leafをlocal/temporaryからcallerの`B + 16 + M + i`へ直接moveする。

scalar/aggregateとも受信側は一度だけ消費するzeroのinboxへ搬送する。
outboxのoffsetは全frameで同じで、logical leafの番号が増えるほど右へ進む。

その後はcalleeの`RETURN_PC`をcallerの`NEXT_PC`へmoveし、calleeのheaderと関数ごとのlocal最大使用範囲を
clearしてpointerをcaller baseへ戻す。共通outboxは各resumeまたは直接returnが消費して0に戻すため、
return時に再clearしない。dispatcher末尾がcallerの`NEXT_PC`を`PC`へmoveする。
共通frame幅とそのpaddingの位置は変えない。return continuationのBには所有関数を記録し、
lowering完了後のdescriptorから最大使用範囲を取得する。未使用paddingは一切書かない。
resumeの`IR_COPY_ABI_VALUE`または`IR_COPY_OUTBOX`は結果をcaller-owned destinationへmoveする。
直接の`return f(...)`はこの受信命令を省略し、return continuationのC_PAGE=1を目印に
VALUE/outboxから親のinboxへ直接moveする。公開CIR用のvirtual return slotは予約したままにし、
serializerでは従来の受信命令とreturnへ展開する。

即値のlocal加減算は内部`IR_ADD_CONSTANT`で保持し、BFではwrap後の定数加算へ直接落とす。
公開CIRでは保持しておいたtemporary slotへSetしてからAddする従来形式へ展開する。

右即値の大小比較は内部`IR_LESS_CONSTANT`で閾値を保持する。BFは左のowned temporaryを
bounded countdownで消費し、定数用cellや汎用SLIDEへのoperand転送を省く。
`>=`は結果反転、`>`／`<=`は閾値+1と必要な反転で表す。閾値256の場合は左の評価を保って
定数結果へ置き換える。公開CIRは予約済みRHS temporaryへのSetと既存Lessへ展開し、形式を変えない。

型検査後、右辺が解決済みconst名・enum値・lenならparserと同じ即値表現へ置き換える。
型の互換性を確認してから行い、local/global変数や副作用を持つ式は対象にしない。

## Dispatcherとpointer位置

continuationのarena `NodeId`は24-bit handleであり、BFのPCは別途採番する2-byteのdispatch codeである。
0は予約し、continuation追加時に65,535を超えるIDを拒否する。
共有portalを使うときは4 accessorを先頭に予約し、site固有のresumeを元のcontinuationの直後へ挿入する。

`balance_dispatch_ids`はBFを出力する前にpage幅を調整する。
entry数が256以下ならpage幅256を使い、それを超える場合は原則`ceil(sqrt(count + 1))`にする。
codeはlow byteをpage幅で繰り上げながら再採番するため、元の連番IDと一致するとは限らない。
page番号とpage内のcodeは連続しており、high/lowの両段に破壊的countdownを使う。

選択されたcaseは`FRAME_BRANCH`を消費して一度だけ実行する。移動先contextの`PC`とbranch flagも
残りのcaseを誤実行しない状態に保ち、次のcodeは`NEXT_PC`へ書く。
dispatcher末尾が現在のcontextの`NEXT_PC`を`PC`へmoveし、offset 0の`ACTIVE`で反復を判定する。

codegenの`position`は現在context baseからのoffsetである。frameを変えるhelperはbaseへ移動して
`position = 0`へ基準を更新する。portal request/resumeも同様に原点を切り替える。
個々のhelperの途中ではscratch上などにpointerを置けるが、trampoline終端は次のcontextのoffset 0である。

### 選択式bit PC dispatcher

既定のbit-PCでは、密なdispatch ID 1..65,535を再balancingせず、必要幅内でbitを反転して表す。
これはBF内部のPC表現だけで、公開CIRとprofileのlogical IDは反転しない。
最大IDを`n`、`b = ceil(log2(n + 1))`（1..16）とすると、通常activationは次の配置になる。

```text
B: head=1 | saved resume[b] | zero | local[M] | unified outbox[O] | F: free packet
0           1..b             b+1    b+2                            W
```

`W = b + 2 + M + O <= 255`。logical local番号は従来の239-cell語彙を維持するため、
`M + O <= min(239, 253-b)`でも制限する。scalar/aggregate返値は同じoutbox先頭を共有し、
全関数voidならO=0。compiler入力の例では13bit、M98、O3でW116（旧3 vector版W156、byte版W117）。
通常の独立16-cell ABI header、CURRENT/NEXTの常設列、return PCの搬送はない。

本体のhelperは従来の抽象座標を使う。`physical_frame_slot(q)`は抽象座標`16+q`を返すが、
`emit_move_to`が通常contextでは実cell`b+2+q`へ解決する。0はpersistent head、7（VALUE）は
outbox先頭、それ以外の1..15はFの後ろの短命scratchへ対応する。portal contextは物理座標のまま。
F+15などが255を超えても、移動をFまでとscratch内に分け、座標のcell overflowを避ける。
これはcompilerの生成時の処理であり、出力BFに動的address計算を追加しない。

実行PCは`F: head | bits[b]`へ生成時に直接書く。dispatcherはheadとbitsを消費してleafへ入り、
通常bodyはWだけ左のBを原点とする。gotoは同じfree packetへ次PCを書く。選択のelse guardは
packet head自身で、最初はliveなhead=1をそのまま借り、下位levelでだけ再設定する。
反転codeのone-first treeはlogical IDの昇順を訪問するため、linked continuation一覧を一度だけたどる。
listの分割scanや並べ替えは不要。leaf前にはheadとcurrent bitsが0になる。
古い括弧を閉じる際は原点を**移動後のoutgoing packet＋17**へ移し、そこでbit/head offsetを参照する。
これらは右のzero windowへ着地し、最終tailの<17でoutgoing packet headに戻る。
新しいPCの再実行は起きない。命令scratchは命令境界で0に戻す。
通常bit contextの11..14はこの既知zeroを使い、Boolean化・NOT・negate・SLIDE比較の
入口で重ねてclearしない。各演算の出口で必要な消費・clearは維持する。
byte contextとraw portal headerはこの省略の対象外であり、従来通り初期化する。
logical ID0は全bit=1としてroot saved resumeを初期化する。all-zero bitsは最大codeを表すが、
head=0ならPCを解釈せず終了する。

callは引数を搬送してから、callerのFをcalleeのsaved resume/headとして使い、calleeのFへ
entryを書く。保存copyのRestoreはfuture saved resumeの最初のbit laneへ借り、引数を復元して
からPCを設定する。従来Restore offset9を使うと、小さいbではcalleeのparameterと重なる。
returnはcalleeの使用localをclearし、saved resume/headを残してそのpacketのheadで終了する。
outboxは受信moveまたは直接returnですべて消費済みなので再clearしない。
そのsaved packetをそのままdispatchするので、resume→NEXT／NEXT→CURRENTのcopyは不要。
Halt/Abortと未使用IDはoutgoing packetのhead=0で停止する。

bit版のCall、Return、Gotoと共有wireへのrequestは、bodyの出口をoutgoing packet headに合わせる。
dispatcher leafはそこから直接`>17`を出し、古い分岐の括弧を閉じる。
Branch、Halt、Abortは通常activationのheadでbodyを終え、leaf側でfrontierへ移動する。
`emit_next_pc`はBranch等の途中でも使うためactivationへ戻る規約を保ち、終端Gotoは
`emit_goto_pc`を使う。Call引数copy後のordinary scratchは既に未来callee内にあるので、
frame幅が一致すればその位置からheadへ直接合わせる。
共有wire bodyのdispatch entryもrequest packetを原点とし、caller headを経由しない。
byte-PCのbody出口規約、portal accessorのpage header上のpacket配置は維持する。

portalは別protocolで、b<=13は64-cell、b>=14は128-cell page headerを使う。0..15は従来の要求・page/payload scratch、
16にはsite resume packet（head＋最大16bit）、33にはaccessor entry packetを置く。
requestはentry packetへ、accessor完了後は保存resume packetへpointerを合わせるだけでdispatchする。
accessor entryの後ろのzero windowが最大33cell先まで必要なため、大きいbではheaderを拡張する。
site resumeは選択した幅のheaderをclearしてcallerへ戻す。PC列はbase pageに残し、page間には運ばない。
このheader拡張は通常のcall stackに加算しない。nibbleで借りる3/4はPCと重ならない。

`--enable-nibble-transfer`とは独立しており、併用できる。byte-PCは明示選択した場合のみ使う。
BFCDBG2ではbit dispatcherに`@P5;`、stable keyに`abi.dispatch.bits`を使い、
互換byte版の`@P1;`／`abi.dispatch.countdown`も維持する。

## 動的aggregate access

source indexは1 cellのまま、型のstrideとfield offsetを使ってlogical offsetを2-byte temporaryへ計算する。
low byteの繰上がりをhigh byteへ反映する。これはcompiler-owned temporaryでありpointerではない。
複数leafのaggregate accessはsnapshotとleafごとの処理にloweringする。

### Localと小さいglobalのinline access

local、および対象regionが255 cell以下のglobalでは、`emit_array_instruction`がcall site内に
countdownを生成する。frame contextに留まったまま対象要素を選ぶので、共有accessorへのdispatchや
local専用portal prefixは不要である。globalの選択要素にはanchor経由で移動する。

高位offsetが0で、低位offsetがregion長未満のcaseだけを実行する。
loadは事前にdestinationを0にし、有効なcaseでは元のpayloadを保存してcopyする。
store/add/subtractは選択したpayloadだけを変更する。

### 大きいglobalの共有portal

regionのlogical baseを`b`、payload offsetを`o`とする。requestのcontextは`b`を含むpageのheaderである。
`o < region length`を判定した後、`b mod 256`をoffset lowへ足し、そのcarryもpage移動へ反映する。
このため有効な16-bit offsetでも、baseのずれによってbase pageから256 page先へ進む場合がある。

page headerはframeと同じ16-cell contextだが、accessor内では次のように使う。

| Offset | Portalでの用途 |
| --- | --- |
| 0..2 | base pageの`ACTIVE`、消費するdispatch `PC` |
| 3..4 | `NEXT_PC`。accessor内では既に0で、nibble時はslotの2桁、byte時は3に一時的なbase carryを置く |
| 5..6 | siteの`RETURN_PC`。base pageに保持し、page間では運ばない |
| 7 | 搬送するbyte（load結果、store/add/subtractの値） |
| 8 | baseのずれを加えたpage内offset。nibble時はaccessorで3/4へ分解して消費 |
| 9 | base pageでの有効範囲guard、load copyの復元scratch |
| 10 | page／payload countdownのbranch flag。各選択で消費して使い回す |
| 11 | byte時はoffset high、nibble時はbaseのずれによるcarry |
| 12..13 | 往路のpage low/high digit |
| 14 | byte時はbase carry、次いで復路のpage low digit。page low選択先で定数設定 |
| 15 | 復路のpage high digit |

初回のテープ、および直前のresumeがbase pageのheaderを0にするため、requestでの再clearは不要。
requestはaccessorとresumeのcodeを既知0のlaneへ加算し、caller temporaryから要求を
移した後、そのpageへdispatcher contextを切り替える。callerの`ACTIVE`は1のままにする。

resumeのcleanupでは、selectorが消費済みの9/10/15を再clearしない。
bit-PCではraw headerの1/2/5/6も未使用なので省く。nibble loadは結果回収時に11..14も消費・零化する。
無効requestで残り得るslot、index、width、store buffer、wide bank byteは引き続きclearする。
3cell結果のnibble分解では、最初のbyteだけscratch9..15をclearし、回収後の次byteは零化済み領域を使う。

byte時はoffset highのcountdownで選ばれた深さから往路の2桁を定数設定する。
page highの選択先で復路highを定数設定し、page lowの選択ではそのhighだけを搬送して
復路lowを選択先で定数設定する。消費した選択digitを複製して往路全体へ持ち回らない。
nibble時はrequestの4桁を保持して使い、byteへの再合成・再分解はしない。
各digitのcountdownで移動量を選び、16-page stride（4,352 cell）／1-page stride（272 cell）の
整数倍だけ必要なfieldを一度で搬送する。digitの値だけ中間pageを順に進むloopは生成しない。
baseのずれによるcarryがあるためlow digitは16まで受け入れ、page 256にも対応する。
payloadそのものを入れ替えることはない。選択したpageで、byte時は256 case、nibble時は
16 group×16 caseのcountdownを実行し、復路digitでbase pageへ戻る。
このpayload selectorはload/store/add/subtractごとに一つで、配列長だけcase全体を複製しない。

終了時はbase pageの`RETURN_PC`を`NEXT_PC`へmoveする。site固有のresumeがload結果をcallerへ
回収し、base pageの16 cellをclearしてanchor経由でcurrent frameへ戻る。
往路の搬送で元のfieldを0にし、要素選択で添字とbranchを、復路で帰路digitを消費するため、
base以外のheaderは要求間で0になる。page間の書込み先を使用前にclearする必要もない。
requestからresumeまでuser codeや別portalを実行せず、global pageの管理領域を非再入で共有する。

現行accessorは、計算後のoffsetがregion長以上ならloadを0、writeを無操作にする。
これはbackendの動作であり、各次元の範囲外indexを検出する言語保証ではない。
多次元indexが範囲外でもflatten後のoffsetがregion内に収まる場合や、offsetがwrapする場合まで
安全性を保証するものではなく、source-levelには引き続き未定義動作である。

## 初期化、終了、制限

初期テープが0であることを前提に、`emit_continuation_program`は`H + W`へ移動してrootの
`ACTIVE = 1`、`PC = main entry`を設定する。`lower_ast_program`はmain entryの先頭にglobal initializerを
宣言順で組み込み、その後でmain本体を実行する。
mainのreturn/末尾は`TERM_HALT`、任意activationの`abort()`は`TERM_ABORT`となり、いずれも現在の
`ACTIVE`をclearしてtrampolineを終了する。終了時に全frameを解放する必要はない。

| 対象 | 現行の制限 |
| --- | --- |
| frame全体 | `16 + M + O <= 255`。dataとoutboxの合計は239 cellまで |
| local / parameter / aggregate return | frameへmaterializeするため1-byteサイズ。上記の合計制限も満たす必要がある |
| BF dispatch ID | 1〜65,535。portal accessorと追加resumeもこの空間を使う |
| global base / 型サイズ / field offset | 24-bitの`WideValue`。加算・乗算のoverflowを拒否 |
| BF動的access region | localは16bit。globalはlarge region用の24-bit offsetに対応する試作。size/物理配置は24bit上限を維持 |

このBF backend自体は、static領域とroot frameを合わせた30,000-cellへの収容判定を行わない。
実行時には生成BFを動かすinterpreterのテープ容量を満たす必要がある。`--unlimited-tape`で
interpreterやRust側のcapacity checkを緩和しても、stage2内部のframe幅やoffsetの表現は拡張されない。
lexerやarena等のコンパイラ自身の制限は[stage2 README](selfhost/stage2/README.md#整数幅とabiの制限)を参照。

配置とaccessの既存回帰は[scripts/verify-selfhost-portals.py](scripts/verify-selfhost-portals.py)、
幅の境界は[scripts/verify-stage2-limits.py](scripts/verify-stage2-limits.py)、
call/return・aggregate・再帰を含むbootstrap全体は[scripts/verify-stage2-selfhost.sh](scripts/verify-stage2-selfhost.sh)で検証する。


## 24-bit global portal試作

large globalは添字のbankを追加し、bank→page→payloadを順に選ぶ。whole-global rootへ
添字を相対化し、unaligned base加算はslot→page→bankへcarryする。3cell spanは全体が
region内の場合だけ処理する。page/bank境界をまたぐときも通常のspanを使う。

wideを含むprogramのpage headerは128cell、3cell bufferが必要なら131cell。
0..15とPC packetは従来用途を維持する。bank byte80を消費し、通常はbank baseごとの
Scan flag81/82を設定する。64bank以上を含むaccess対象がある場合は後述のbit経路を使う。
83/84の旧復路digitは使用しない。
entry packetのzero window50..66は保持する。shared wireはindex bankを84、high digitを88に
置く（wireとpage headerは別座標）。通常activationの予約は増やさない。
byte/bit dispatcherとnibble OFF/ONを同じ契約で扱う。小さいglobal/localのoffset幅は変えない。

公開CIR version 3のwide array recordはopcode39..42、data/low/high/bank/width各1byte、
baseとcells各3byte。scaled offsetとconstant offsetは43/44。width>1はload/store専用。
従来version 1/2のrecordは維持し、wide命令がない場合はversion 2のまま出力する。
Rust typed CIRの`LogicalOffset.bank`は省略可能で、globalだけに許す。


wideのbit-PC＋nibble要求はslotのlow/high digitをheader3/4へ直接渡し、header8でbyteへ戻さない。
page digitと同様、accessorでの再分解を省く。unaligned baseのcarry補正では52..54をaccessor内部の
一時値に使うが、dispatch入口とexitでは0にする。bank/page移動は3/4を搬送し、payload selectorが消費する。
byte-PCは3/4のNextPcを維持し、slotは従来のheader8で渡す。予約幅と公開CIRは変えない。

Scan経路では、bankをBとするとforward flag81はbank `[0,B)`、backward flag82はbank `(0,B]`に1を置く。
forward ScanはBの0で、backward Scanはrootの0で止まる。一つ先のbankへは進まない。
往路はbank byte80の外側loopを搬送完了まで開いたままにし、選択bankの0で閉じる。
復路の実行条件には既存のbackward flag82を使い、cleanupでrootの0へ戻して閉じる。
独立した往路guard85は不要で、復路guard86もScanでは使わない（tree経路のみ使用）。
bank0ではbyte80/backward82がともに0なので、同じcell間のtransferを実行しない。
page往復中もScan flagは各bankのbase pageに置いたままにする。
結果回収後はbackward Scanの帰路で両flag列を消し、rootへ戻る。

bank間のpage/slot添字は、header89..96をbitとしてcountdownで分解して搬送する。
4bit添字は15段、full byteは255段で、bit桁上がり時の差分だけを書き込む。
分解中のbit Scanは不要で、隣接88/97は0のまま。nibble ONならpayload/span幅もbitで運び、
OFFではそれらはbyte単位のまま。
各fieldの変換後にbit scratchを消費し尽くす。両flag列もdispatch前には0へ戻る。
無効requestはbank byteだけをcleanupし、Scanを開始しない。header幅と通常frame幅は不変。
shared wireのbit-PC＋nibble分解は消費済みpacket16..20をbyteごとの一時領域として借用し、
next PC設定前に全て0へ戻す。保存resume PC66..81には触れない。

`prepare_array_portals`はaccess対象のregionごとに、`cells - 1 + base.low`の上位byteを調べる。
page-alignedなportal rootに対する最大bankであり、前のglobalによる先頭のずれも含む。
最大bankが63以上なら、program共通のwide accessorをbit分岐へ切り替える。
最大bankに必要なbit数（1..8）だけ発行する。宣言のみでaccessしない配列は選択に影響しない。

bit経路はflag列を作らず、bank bitsと要求metadataの連続packetを`2^i bank`ずつ移す。
往路はbitを保持し、復路は不要になったbitを消費する。長距離transferはpacket全体のslideで共有する。
bank bitsは100から、metadata nibbleはその直後に置き、最大20cell＋sentinelまで。
join97とbyte分解用bits81..88は一時的に借り、dispatch前に消費する。
bank indexも同じcountdown分解を使い、選択済みbit幅に収まる有効indexだけを受け付ける。
通常のPC、header幅、frame、page/payload選択は変更しない。bank0は分解・搬送を省く。
この経路のpacketはnibble flagにかかわらずnibbleを使う。容量だけでの選択なので、
大きな配列の先頭だけを使う場合に速くなる保証はない。

## 有限左向きstackと二つのglobal pool

`concat-stage2-compiler.sh`の既定target。`--enable-left-stack`でも明示選択できる。
同時にbit-PCを選択する。`--stack-kib=N`で1〜16383 KiBを指定でき、省略時は256 KiB。
`--disable-left-stack`で右向きstackへ、`--disable-bit-dispatch`で右向きstack＋byte-PCへ戻す。
Rust製backend自体の配置は変えない。生成BFの実行には予約容量とglobal領域を収容できるテープが必要。

```text
0 ... free frontier | persistent activations ← | anchor A | scratch/fixed | compact pages | heap pages →
A = N * 1024
root persistent head = A - W
callee head = caller head - W
ordinary frontier head = current head - W
```

frame内のoffsetは右向きのまま。call/return、引数・outbox搬送、anchor Scan、dispatcherが
ordinary bodyへ出入りする移動だけを反転する。global portalのPC packetは従来の右向きoffsetを保つ。
一時packetの正offsetをpersistent frameへ重ねないため、Wは既存算出値と96の大きい方とする。
通常activationのlocal/outbox容量上限は変更しない。stackの下側には他領域を置かず、容量超過は
テープ左端超過で停止する。実行ごとの明示的なstack上限比較は生成しない。

anchor右7..13をnibble scratchに使い、16以降に固定context領域とglobal page領域を置く。
固定contextには左側のprivate frontierを追加し、返値bufferは従来通りcontextの右側へ分離する。
動的stackへ戻るScanと固定context間の直接搬送は同じ距離helperを使う。

globalは最大65,536 logical cellのcompact poolと、それ以外を置くheap poolへ分ける。
最初にscalar/struct、次に配列をそれぞれ宣言順にcompactへ試し、収まらないものをheapへ置く。
compact配列は最低256cell、容量を覆う次の2冪境界へalignする。scalar/structはpackedのまま。
initializerの実行順序は宣言順を維持する。compactは上限分を予約せず、実使用量とpadding、
page headerのみを確保する。各poolの最終pageだけ256cell単位へ丸める。

logical addressはcompact終端からそのままheapへ続き、64KiBの仮想的な空白を挟まない。
heap側のalignとBF navigationではcompact終端を引いた相対addressを使う。
最初の大配列はheap相対bank0に配置できる。payloadは両poolとも同じpage構造とし、
一組の共有accessorで処理する。scalar/定数addressへのアクセスは直接移動を保つ。

共有portalは配列ごとのbase pageへ移動せず、その配列が属するpoolのpage0 rootへ送る。
配列のbaseのlow byteはcallerで、mid/highは共有wireまたは要求のroot到着時に加える。
搬送用baseだけをpool相対にし、CIRと共有wireの識別には元のabsolute logical addressを使う。
相対base/capacityが同じでも異なるrootの配列を混同しない。
carryとpage digit再構成の一時値52..56はdispatch前に消費し、liveなvalidity9には復元しない。
heapがbank0を超える場合はnarrow regionも共通wide accessorへ送り、bank選択幅は
heap相対の最終addressで決める。compactのbank値は常に0で、bank移動をskipする。
汎用selectorの表現範囲は実際の確保量とは別であり、配列ごとのvalidity判定を維持する。
無効なspanでcompact末尾から隣のheapへ進むことはない。

公開CIRは論理配置を出し、Rust consumerは自身のABIで実行する。左向きstackの容量や
物理配置をCIRへ追加していない。このtargetは新しいheap型・pointer・allocation intrinsicを導入しない。

このtargetでは255セル以下の動的global accessも共通portalへ送り、配列別のinline selectorを
複製しない。3セルのglobal aggregate／load/storeも同じ共有spanへまとめる。local配列の
通常のaggregate読書きは従来のinline scalar展開を維持し、global専用span IRへ送らない。
load/store intrinsicのremote側は、従来通りglobal cell配列に限定する。

heap側の大きいglobal（256セル以上）は相対slot 0へ、64KiB以上は相対page 0へalignする。
両poolとも宣言全体がpackedで収まる24-bit address spaceの残りだけをpaddingへ使い、
予算不足ならそのglobalはpaddingを省く。これは左stack targetだけの配置であり、
user heapのread/writeやallocation intrinsicは導入しない。

nibble portalはbase.lowが0で、有効なoffsetのpage範囲がbaseのpage nibbleからcarryを
生じない場合、page定数をdigitへ直接加える。byteへのpack・加算・carry判定・再分解を省く。
非align baseや大きい範囲は既存の汎用加算を使う。invalid requestはselectorを実行せず、
既存のcleanupでdigitを消費する。型のfield offsetとglobal間の独立性を維持し、公開CIRにも同じalign済みlogical baseを出力する。

左stackのpage経路では、上位の帰路digit15を16-page blockの入口へ残す。
下位page往復は先にその入口へ戻るため、digit15をpayloadのpageまで運んで戻す必要がない。
wide accessorはslot carryをpage byteへ正規化済みなので、low digitの16は生成しない。
この経路のselectorは0..15だけを出し、narrow経路のcarry16対応は維持する。

Scan bank搬送のbit幅は値域に合わせる。nibble有効時のspan width（1または3）は2bit、
slot/page digitは4bit、payloadと加減算operandは8bit。nibble無効時のbyte搬送は維持する。
bank treeでもspan widthは既にnative digitなのでbyte分解を省き、add/subで未使用の
aggregate bufferはbankへ搬送しない。いずれも左stack実験内の生成方式で、headerサイズは変えない。
