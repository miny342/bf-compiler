# selfhost実装の読み方

変更時に追う契約と、その定義場所をまとめる。物理配置の全体仕様は
[ABI-selfhost.md](../../ABI-selfhost.md)、実験の採否は
[SELFHOST_CANDIDATES.md](../../optimize_logs/SELFHOST_CANDIDATES.md)を参照する。

## sourceからBFまで

1. `02_lexer`、`07_ast_parser`がarena上にASTを作る。
2. `07_macro_expansion`、`08_semantic`が展開・名前解決・型と配置を確定する。
3. `09_continuation_ir`が命令列とterminatorを作る。レコードの読み書きは
   `09_ir_records`にまとめる。
4. `10_portal_codegen`が必要な要求を分割し、`10_portal_wire`が共有搬送を登録する。
   登録・listの接続を終えてからdispatch IDを確定し、本体を出力する。
5. `10_abi_codegen`と選択した`10_dispatch_bytes`／`10_dispatch_bits`がBFを生成する。
   `09_bf_serialization`が圧縮出力を担う。公開CIRは`11_cir_serialization`へ進む。

`concat-stage2-compiler.sh`は既定で左stack＋bitを選び、byte／bitの実装を一方だけ連結する。
`--disable-left-stack`は右stack＋bit、`--disable-bit-dispatch`は右stack＋byteを選ぶ。関数名の書換えは行わない。
`main`／`compressed`／`profile`は出力形式、`cir`は公開CIR、`test`は旧parserも含む内部回帰用。
ファイルの単純な全結合は選択実装が重複するため使わない。

## 診断

`01_diagnostics`が位置counter・code別の文面・token/name表示を管理する。
lexerの`read_lex_character!`は入力を置換する前に共有関数`diagnostic_advance`へ以前のlookaheadを渡す。
カウンタ分岐を全読込箇所へmacro展開すると自己コンパイル費用が増えるため、この本体は共有する。
entryの`read_character!`はI/Oだけを行う。identifier内は改行しないため、columnをlocalで更新して最後に書き戻す。
lexer内のlocal lookaheadにも同じ契約を適用し、`next_token`はtrivia後の位置を保存する。
`parse_ast_program`がcompile unitごとにcounterと診断状態をresetする。

`fail`はmarker＋既存2文字code、文面、contextを出してabortする。
`fail_lexical!`は現在の文字の位置、通常のparser失敗はtoken先頭を使う。
`consume`は失敗時だけ期待tokenを登録する。`fail_named!`も失敗時だけ対象名を登録する。
後段はphaseを切り替え、parserの最後の位置を意味解析エラーへ流用しない。
ASTにsource位置を追加する場合は、macroの複製元・呼出箇所を区別する規約も別途必要になる。

## lexerの先読み状態

`read_character!(place)`はentryで定義する入力macroで、読み取ったbyteを指定placeへ置く。
productionは直接`input()`し、内部testは同じinterfaceでfixtureの次byteを返す。
macro側は共有`current_char`の更新を前提にしない。

`skip_trivia`と`read_name`はlocalの文字を進め、終了時にだけ`current_char`へ公開する。
識別子の長さもlocalで数え、完成時に`token_length`へ置く。途中で呼ぶ分類関数は
引数だけを使い、共有lookaheadや長さを観測しない。新しいhookや診断でその状態を
読む場合は、localを引数で渡すか、呼ぶ前に共有状態へ反映する必要がある。
number／string／escapeは従来どおり共有lookaheadを使う。

`next_token`の記号選択は、trivia・EOF・識別子・数値の判定後にlocalの文字から
ASCII順の差分を引き、各記号を0との比較で選ぶ。差分の累積値はコメントの記号と
一致させる。入力を読むまでは共有`current_char`を変更せず、選ばれたcaseだけが
通常どおり先読みを進める。cellのwrapを含む全256値で記号は一意に選ばれる。

## 三種類の座標を混同しない

| 座標 | 定義場所 | 意味 |
|---|---|---|
| arenaのfield offset | `06_arena` | packedなAST／IRレコード内のbyte位置 |
| IR上のfieldの用途 | `09_ir_records` | 同じarena位置をopcodeごとにどう解釈するか |
| BF上のslot／packet位置 | `10_abi_layout` | 生成programのメモリ位置・抽象ABI slot |

例えば`ARRAY_IR_FIELD_OFFSET_LOW`は「添字lowを置くlocalの番号」を格納するarena field。
`WIRE_INDEX_LOW`は生成BF上でその値を搬送するpacketの位置であり、別の座標である。

`NodeId`の識別情報はbank/page/slotで、struct内ではarenaと同じpage/slot/bankの順に置く。
`arena_node_read/write`はこのstructへ直接load/storeし、別の3byte配列を経由しない。
`WideValue`はlow/mid/high。
命令addressの変換は`instruction_address`／`set_instruction_address`を使い、
同じ3byteだからという理由でstruct全体を代入しない。

通常のscalar IRは`NODE_SCALAR_INSTRUCTION`の10cellレコードを使い、7/8/9へ
opcode・destination・sourceを連続配置する。`append_ir_instruction`とBF emitterは
この3byteを一括で書く／読む。sourceは`instruction_source`を使い、array命令の
offsetを表すNAME fieldと混同しない。array/global/offset命令は従来の18cell viewを使う。
literal string用のAや公開CIR用のA_SLOTも10cell内に収まる。

struct literalとfield initializerはそれぞれ15cell。literalのNAMEはparse時の型名から
semantic後の型handleへ変わり、Aは記述順のinitializer list。initializerのNAMEはfield名、
Aは値式、Bはsemanticで解決したfield宣言、NEXTは次のinitializerである。
macro複製時は型名・field labelを保ち、値式だけを通常のhygiene規則で複製する。
loweringは省略fieldだけにzeroを書き、その後、指定fieldを記述順にlowerする。
新しいIR opcodeや公開CIR recordは追加しない。

定数解決中の`len`はoperandの宣言型だけで長さを求める。
`const N = len(S { ... }.other)`でSの別fieldがNを配列長に使う場合もあるため、
この時点でliteral全fieldのlayoutや値式を検査しない。
全宣言のlayoutとfunction descriptorが揃ってから、constant initializer全体を型検査する。
非評価operand内の未知fieldや不正なcallもそこで拒否し、実行はしない。

`NODE_CALL_ARGUMENT`も10cellで、7/8/9を搬送セル数・送信元local・送信先localの
一括viewとして使う。7は宣言kindではなく、scalarなら1、aggregateなら実幅である。
A_SLOT5はsourceのpreserve。通常call／fixed call／公開CIRで同じ意味を使う。

continuationのIDは`CONTINUATION_FIELD_ID`（18..20）へNodeIdのhigh/low/zero順で
格納し、通常21cell／fixed属性使用時28cellを確保する。`FIELD_DISPATCH_LOW/HIGH`は
expression/global addressの別viewなので、IDをその番号で直接読まない。
fixed contextは21..23、fixed sourceは24..26、fixed cellsは27。
`lowering_dispatch_id`はlowering中のappendだけに使う。listが空なら1へ再初期化し、
portal/fixedのspliceや最終ID再採番が始まった後は使わない。

`FIELD_KIND`はレコードの先頭byte（offset 0）。`node_kind`と`allocate_node`のkind書込は
汎用offset helperを通さず直接cellを読む／書く。field配置を変える場合はこの契約も更新する。
`node_cell_count`の判定順は最適化されているが、kind番号・各サイズ・未定義kindのB/U診断は維持する。

名前のintern bucketはparse中だけNEXTを所有する。同じ名前を再発見したらそのhandleを
先頭へ付け替えるが、spelling・canonical identity・arena確保順は変えない。
semanticの宣言索引は後で同じNEXTを別用途へ再利用するため、internのchain順を
宣言順や長期間有効な走査位置として保存しない。

`wide_add_cell(left, right)`は24bit値へbyteを足す。汎用`wide_add`と同じ値と
carry overflow診断B/Mを返すが、上位2byteに対する加算と引数用のzero詰めを省く。
右辺がwide値なら汎用版を使い、呼出し側でbyteへ切り捨てない。

## BFの移動primitive

- `emit_raw_move`は常に物理座標間の移動。pointer位置は戻り値として返す。
- `emit_move_to`は選択したdispatcherの座標変換を通す。
  byte版は物理座標のまま、bit版のordinary contextではlocalと一時scratchを別領域へ写す。
- `set_dispatch_context!(1)`はordinary、`!(0)`はrawなpacket／portal座標。
  これはcompilerの状態で、生成programがruntimeで座標変換するわけではない。
- `emit_linear_move!`はraw移動本文の共有macro。byte版とraw版に同じ本文を展開する。

ordinary slotのまま`emit_raw_move`へ渡したり、packet位置にordinary変換をかけたりしない。
contextを切り替える関数では、戻り値のpositionがどちらの座標かも追う。

`emit_ir_instruction`も実際の終了positionを返し、命令の間では0へ戻さない。
local loopはopen/closeともcondition上で括弧を出すので、skip経路も同じ位置へ合流する。
terminatorが自分の処理に必要な位置合わせを行う。

通常call/returnの搬送helperはpersistentなlocal/outboxだけを受け取り、
`dispatch_persistent_offset`で位置を確定してframe境界を直接またぐ。
移動量は`W-source`と`destination`等の同方向の二項に分け、合計が255を超えても
cell演算でwrapさせない。helperはsource側frame内の実際のpositionを返し、0へ戻さない。
bit版の保存copyはfuture calleeのsaved PC先頭を復元用に借り、PC設置前に0へ戻す。

storeの直後が`return;`なら、bufferを再利用する命令がないのでsnapshotを省略できる。
現在の添字評価はcaller localを書き換えず、要求の全addressを計算してからbufferを消費する。
暗黙returnや一般の後続命令へこの判定を広げてはいない。caller localを変更できる式を
追加する際は、callのborrow判定とこのstore判定の前提を更新する。

## portalの要求から復帰まで

`10_abi_layout`にpacket配置と各phaseで生きる値を定義する。通常local frameを
portal用に常設拡張せず、callerの先にある空きpacketを要求中だけ使用する。

| phase | 実装 | 主な処理 |
|---|---|---|
| 登録 | `find_portal_wire` | region／read-store別にwireと対のreturnを共有、最大幅を記録 |
| caller要求 | `emit_wire_request` | 添字・入力値・validity・幅・caller resume PCをpacketへ準備 |
| 共通往路 | `emit_wire_body` | packetから配列のbase page headerへ搬送 |
| 配列操作 | `emit_portal_accessor` | page往路、payload選択、page復路。dispatcherを途中で跨がない |
| 共通復路 | `emit_wire_return` | 結果をpacketへ戻し、headerを掃除して保存PCを復帰 |
| caller再開 | `emit_wire_resume` | packetの結果をcallerのlocalへ移して消費 |

添字／store値のlaneは6cell間隔、high digitはlowから4cell先。
`WIRE_DATA`は往路のstore digitと復路の連続結果bytesで共用する。
最初のstore laneのguardは`WIRE_WIDTH`と同じ位置なので、**幅を書くのは引数分解の後**。
保存PCはbyte版で2cell、bit版で必要bit数だけ使うが、領域は最大16cell分ある。
配列headerのresume PCと、packetに保存したcaller resume PCは別の帰路を表す。

bit-PC＋nibbleのbyte分解はpacket16を入力として16刻みのcountdownを反復し、
最終laneへlow/high digitを直接作る。packet17..20も一時使用するが、next PC設定前であり、
現在のPCは消費済み。16..20はbyteごとに全て0へ戻す。byte-PCは従来の分解を維持する。

`prepare_array_portals`はnarrow/wide各4操作の利用を収集する。span load/storeも対応する
scalar操作へ正規化する。未使用操作の予約IDは残し、selector本体の代わりに停止する小さい
accessorを出す。IDの密な並びとrequest側の固定offsetを維持するためである。

共有wireを使わない要求も`emit_portal_request`／`emit_portal_resume`に残る。
fixed contextやscalar-only等の経路も含めて確認する。公開CIRはBF固有wireを公開せず、
従来のtriple load/storeをscalar命令へ展開する。wide globalはversion 3で3cell spanを保持する。

headerのscratchはphaseによって役割が変わる。特に9はvalidityの消費後に復元用や
aggregate markerへ使われる。単なる固定名への置換で寿命の違いを隠さないこと。

## arenaの0保証

初回はtapeが0で、未確保領域も0。`allocate_cells`はcold時にclearを省き、cursorを進める。
`release_last_node`でcursorを巻き戻す場合は解放領域を0へ戻して、この条件を保つ。
2回目以降のresetでは`arena_reused`が立ち、確保時に従来のclearを行う。

cursorの更新先はreset／allocate／releaseの三か所。新しいrewindや空き領域への書込みを
追加する際はこの不変条件を見直す。自己コンパイル固定点だけではstale fieldを見逃すため、
内部testのdirty node解放・再確保とreset後の再利用も実行する。

## 確認する経路

変更範囲に応じて既存scriptを使う。

- memory／portal：`scripts/verify-selfhost-memory.py`。
  byte/bit × nibble OFF/ONで、scalar/triple・page/bank境界・無効span・再帰・fixedを確認する。
- 座標／PC：`scripts/verify-selfhost-bit-dispatch.py`。
  16bit、255cell frame、scratchがbyte座標を超える場合、保存PCとportalの分離を確認する。
- arena：`scripts/verify-selfhost-arena-advance.py`と`test` entryの内部回帰。
- source構成／backend：自己入力の固定点に加え、同じ固定入力を変更前後のcompilerへ渡す。
  source自体を変える自己コンパイルでは、PC番号や幅の変化による差も含まれる。

RLEはnative全最適化ONの論理counterでも比較できる。実RLE-onlyの小fixtureでcounterを
照合し、大きい自己入力の実行時間とは区別する。


## wide globalの追加契約

`09_wide_offsets`はwhole-globalをrootとして3byte添字を構築する。定数prefixも同じrootへ
寄せ、公開CIR側で同一配列が重複regionになるのを防ぐ。INDEX/FIELDのprojection amountは
Cの3byte、projection kindは専用field20に置くため、これらのAST recordは21cell必要。

`10_portal_wide`のbank制御はheader80..86へ置く。bit dispatcherの入口head33は
閉じ括弧のunwindで50..66を0として読むため、この範囲へ非0の要求を置いてはいけない。
Rustのwide helperは処理後にordinary contextへ戻ってからunwindする別規約であり、
両backendのheader番号を見た目で揃えない。wide portalのpage stride変更時はbyte/bit双方の
`physical_page_origin`、headerサイズ、pageとbankの往復を合わせて確認する。


wide loweringのoffset3byteはowned temporaryである。最後の要求ではportalへ直接渡し、
後続要素が残るときだけsnapshotを作る。span3も一要求なので元offsetを直接消費できる。
nibble要求のpage往路digitはportal入口でも保持し、unaligned baseのslot carryがある場合だけ
byteへ戻して補正する。bank境界で終わるscalar領域のvalidityはbank一つの比較で足りる。


byte-aligned wide projectionでlaneがまだ0と証明できる場合、index式をlow/mid/bankへ直接lowerする。
別temporary＋IR_ADDは作らず、一般strideや重複加算では従来のscaled命令を使う。
wide bit-PC+nibbleではslot digitもcallerからheader3/4へ保持する。carry補正は53/54を
accessor内だけで借りて消費し、dispatcherがunwindするときには必ず0へ戻す。
byte-PCの3/4はNextPcなので、同じ最適化を適用せずheader8のbyte経路を使う。

bankは固定strideのScanで選択する。bank byte80の消費中に、81へ`[0,B)`、82へ`(0,B]`の
flag列を作る。選択bankの81とrootの82が0なので、往復とも一つ先のbankを読む必要はない。
要求はrootから選択bankへ直接運び、途中のbankでは要求fieldを転送し直さない。
85はrootの往路guard、86は選択bankの復路guard。bank0は両方0で搬送を省く。
結果回収後、82の帰路で直前bankの81も消し、全flagを0へ戻す。
page往復の間は各bankのflagと86をbase pageに残す。

bank搬送はzero guard88、bit89..96、overflow97を変換scratchとして使う。
添字は常にbit搬送、nibble ONならpayloadもbit搬送する。OFFのpayloadはbyte搬送を維持。
sourceが0なら変換全体を省き、byteごとにscratchを消費し尽くす。
dispatch前には80..97も0。無効requestはScanを始めず、残るbank byte80だけをcleanupする。
旧bank復路digit83/84と最大bank数によるselector展開は廃止した。

pageの復路digitは、往路の選択先でそのarmの既知定数として設定する。
high選択の後は復路highだけをlow選択先まで搬送し、復路lowはlow選択先で設定する。
callerとbyte分解は往路digitだけを作る。byte時の14はpage選択前のbase carryとしては使うが、
accessorのcarry補正で消費済みにしてから復路lowへ再利用する。header幅と帰路の順序は不変。
