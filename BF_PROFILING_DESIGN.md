# Brainfuck実時間profiling設計

## 文書の位置づけ

この文書は、`bf-compiler`が生成したBrainfuckについて、実時間を主眼としたprofilingを行うための
artifact、compiler provenance、interpreter、CLI、report、検証方法を定める。

最適化の優先順位と導入手順は[BF_OPTIMIZATION_PLAN.md](BF_OPTIMIZATION_PLAN.md)に定める。
この仕様のversion 1は実装済みである。未実装のself-host compiler自身からのmarker生成、profile比較toolは
本文で明記する。wire formatを変更する場合はformat versionと本文を同時に更新する。

## テキスト圧縮BFとの併用

`bfc --compressed-bf` の `@BFCRLE1;` 形式も受け付ける（[実行仕様](SPEC.md)）。
profile map v1のrangeは展開後のBF命令ordinal、identityも展開後の命令列なので、
同じBFの非圧縮版とmapを共有する。圧縮でwire format versionは変えない。
inline profileでは圧縮ヘッダを先頭に保ち、その後にdebug headerを置く。
marker境界はrunを分割し、`@P` のsite IDを反復数として解釈しない。
interpreterのエラーbyte offsetだけは、実際に読み込んだ圧縮テキスト内の位置になる。

## RemoteTransfer（Scanを含む転送loop）

interpreterは通常BFと圧縮BFの両方でRemoteTransferを標準で有効にする。
`--disable-remote-transfer`（libraryでは `RunOptions.disable_remote_transfer`）で
この最適化だけを無効にできる。BF生成やcompiler ABIの変更は不要。

候補は、先頭が加算delta ±1で、Move/Add/単独Scanだけからなる32命令以下のloop。
実行時にtapeを変更せず経路を調べ、次をすべて確認してから一括加算する。

- loop末尾のpointerが先頭と一致する。
- Scanが検査するセル（停止したゼロセルを含む）と、値が変わるセルが重ならない。
- 先頭セルの1周あたりの正味deltaが ±1である。
- 全経路が割当済みtape内に収まり、費用集計が表現可能である。

経路が不変なので複数の転送先・加算係数にも対応できる。成立しない場合は
元のloopを実行し、テープ拡張・境界エラーとそのsource offsetを保つ。
初期値0では経路に触れずskipする。探索中もprogress/interruptを確認する。

raw/RLE命令数、論理的なpointer distance、loop進入／反復回数、最大pointerは
元のBFの意味を保つ。native operationは一つになり、費用は融合範囲のsiteのLCAへ
帰属する。したがって最適化前後で個々のsiteの順位や時間が一致するとは限らない。
探索そのものをraw BF命令数へ加算しない。
`remote_transfer_loops`、`remote_transfer_iterations`、`remote_transfer_fallbacks` を
通常statsとprofileのglobal/site countersに出す。sample modeのsiteは従来通り
samplingを主体とし、exact/counters modeのような命令counter集計は行わない。

比較は `scripts/remote-transfer/run.py` で同じBFを有効／無効にしてAB/BA順に実行する。
profilingなしの実行時間・parse時間・全体時間を分け、全runの出力hash、raw/RLE
命令数、最大pointerの一致を必須とする。

## Portalの詳細siteとコンパクト再現

2026-09-15に既存のABI siteを細分化した。CLI・map v1形式・生成BF命令列は変更しない。
`--profile-granularity continuation`でも次の子siteを取得できる。

| key | 測る処理 |
| --- | --- |
| `abi.portal.stage.offset/payload/pc` | global要求の準備 |
| `abi.portal.route.field.<field>` | 7要求byteそれぞれの親。offset、payload、accessor/resume PCのlow/high |
| `abi.portal.route.decompose/pack` | byteのbitカウンタ化、二つのnibbleへの合成 |
| `abi.portal.route.transport.unary/nibble.1/nibble.16` | unary／low nibble／high nibbleの搬送 |
| `abi.portal.offset.split/prepare` | offset分解と移動量準備 |
| `abi.portal.window.<right/left>.jump.<1/16/256>` | 各桁の移動loop全体 |
| `abi.portal.window.exchange` | 制御laneとpayloadの交換 |
| `abi.portal.payload.select/transfer` | 要素選択と選択後の転送 |
| `abi.portal.resume.clear/transport/deliver/advance` | 後処理、frameへの搬送、結果格納、次のleafへの進行 |

2026-09-16からRust backendのbyte搬送はunaryを既定とし、
`--enable-nibble-transfer`で従来のnibble搬送を選ぶ。
`route.decompose/pack`と`route.transport.nibble.*`は有効時だけ現れる。
`offset.split`とwindowのbase-16移動は別処理であり、常に維持する。
生成BFが変わるため、切り替え時はBFとmapをセットで再生成する。

`abi.portal.request`のattributesには静的なregion、function、cells、leaf、
accessor/resumeのencoded PCを記録する。小型化でPCの値まで小さくなる交絡を確認するために使う。
共有routerの実際の呼出し元を動的に追跡する仕組みではない。

子siteは完全な転送loopを囲み、native融合後も分解・搬送の共通親が別になるようにする。
最適化を止めるmarkerやBF命令は追加しない。融合が処理境界を跨ぐ場合はLCAに費用を残す。
親の残余を子に推測配賦せず、exclusive sampleを足してtotalと照合する。

再現・測定は[`scripts/portal-profile/README.md`](scripts/portal-profile/README.md)を参照。
production optimizerの抜粋、global/frame配列、production request搬送単体を使い、
profileなしの時間測定とsample/countersを別実行する。各processは60秒で打ち切り、
長時間のcompiler自己入力実験は含めない。sample modeのcounter未計測や、logical scanと
RemoteTransfer内部probe費用の違いは従来の制約を維持する。

## sourceの直接Frame loweringとIR identity

HIRのローカルな非ゼロwhileと単純なscalar操作は、仮想セル割当て前に直接Frame命令にする。
`x != 0` / `0 != x` / `x` のloop条件ではx自身を非破壊に検査し、ローカル変数のOutputを
直接参照する。定数代入・定数加減算にも一時セルを作らない。
値として使う比較結果の0/1化、引数のsnapshot、call/return/portal/abort等の境界は保持する。
これはHIR loweringの簡約であり、`--disable-local-control-flow`が切り替える後段のCFG復元とは独立。

lowering結果の変更を旧設定と区別するため、direct IR runnerのartifact identityは
`bfc-ir-artifact-v3`に更新する。source/CIRのphase設定helperとfixtureもv3を使用する。
旧v2を含む設定は再生成が必要。BF profile mapのschemaとBFCRLE形式は変更しないが、
最適化前のBF mapを新しく生成したBFへ流用せず、必ず同時生成する。

## 目的

- self-host testとbootstrap verificationのwall timeを支配する処理を特定する。
- BF sourceのload/parse、fast IR build、executeを分離して測る。
- source function、continuation、FrameInstruction、ABI templateへ実行costを帰属する。
- compiler最適化前後およびABI version間で同じ分類のprofileを比較する。
- profilingを無効にした通常BFの実時間を最適化の採否値として維持する。
- Rust compilerで得たtemplate単位の知見をBFC製compilerへ移植できるようにする。

## 非目的

- 任意の外部Brainfuck処理系で共通に使えるdebugger protocolを標準化しない。
- cycle-accurateなhardware performance counterを初期versionで提供しない。
- 各raw BF命令の実行前後でclockを読む方式をdefaultにしない。
- profiling実行のwall timeを、通常実行の性能値として扱わない。
- 初期versionではsource-level breakpoint、step execution、tape viewerを実装しない。

後からdebuggerを追加できるようにprofile siteとsource locationは保持するが、最初の目的は時間の
attributionである。

## 測定の二系統

### Baseline measurement

profilingを無効にし、markerを含まない通常BFを実行する。最適化の合否はこの結果で決める。

次の時間を記録する。

| 項目 | 範囲 |
|---|---|
| `source_read` | CLIがBF artifactを読み込む時間 |
| `profile_map_read` | sidecarを読む時間。baselineでは0 |
| `parse` | BF 8命令の抽出とbracket対応表の構築 |
| `fast_ir_build` | RLE、clear、scan、linear transfer等への変換 |
| `execute` | inputを受け取った状態からBF終了まで |
| `output_write` | 実行結果をCLI stdoutへ書く時間 |
| `process_total` | CLI開始から正常終了直前までの内部計測 |
| `external_wall` | benchmark runnerが観測するprocess全体のwall time |

`external_wall`を最終的な主指標とし、内部区間は差の原因説明に用いる。repository testの実際の実行形態が
複数processやpipeを含む場合は、そのscript全体のwall timeも別に測る。

### Attribution profiling

profile mapまたは埋め込みmarkerから各BF命令のprofile siteを解決し、site別counterおよび時間分布を
収集する。attribution実行にはoverheadがあるため、baselineとは別runにする。

profiling modeは次の三つとする。

| mode | 内容 | 用途 |
|---|---|---|
| `counters` | site別operation counter | exact countが必要な調査 |
| `sample` | wall-time samplingのみ | 大きなself-host workload、低overhead |
| `exact` | profile block境界でclockを読む | microbenchmark、短いprobe |

## Profile site model

### ProfileSiteId

`ProfileSiteId`は一つのcompilation artifact内だけで有効な非負`u32`とする。ID 0はartifact rootに予約する。
異なるcompile間で同じ数値IDが同じ意味を持つとは限らない。比較にはsite kindとstable keyを使用する。

```rust
struct ProfileSiteId(u32);
```

### Site hierarchy

各siteは0個または1個のparentを持つ。root以外のsiteは必ずparentを持ち、cycleを含んではならない。
一つのBF命令は一つのleaf siteへ属し、report時にparent chainへinclusive costを集計する。

標準階層は次を基本とするが、存在しない層は省略してよい。

```text
artifact root
  -> source file
    -> source function
      -> continuation
        -> FrameInstruction or Terminator
          -> ABI operation
            -> BF template variant
```

compiler生成の初期化やdispatcherのようにsource functionへ属さない処理は、root直下のABI siteへ置く。

### Site fields

```text
id             u32
parent         u32 or null
kind           stable ASCII string
stable_key     stable ASCII string
label          human-readable UTF-8 string
source         optional SourceSpan
attributes     string-to-string map
```

`stable_key`はcompile間の比較に使用する。連番だけを含めず、可能な場合は次のような構造的名称にする。

```text
abi.dispatcher
abi.dispatch.case.low-byte
abi.portal.divmod.fixed-16
abi.portal.window.right
function.compile_program_stage5
frame_instruction.transfer
terminator.call
```

continuationのようにsource変更で対応が変わりうるsiteは、function stable key、source span、terminator kind
などをattributeへ持たせる。完全なcompile間対応が取れない場合はkind単位で集計する。

### SourceSpan

```text
file_id        u32
start_byte     u64, inclusive
end_byte       u64, exclusive
```

line/columnはmap生成時またはreport表示時にsource file tableから計算する。UTF-8 byte offsetを正とし、
Unicode scalarまたは表示columnをartifactのidentityに使用しない。

## Compiler内のprovenance

### Annotated BF IR

ABI backendはprofile siteを持つ内部BF IRを生成する。既存のpublic `BfInstruction` APIを直ちに変更せず、
内部wrapperまたは平行するinternal typeを導入してよい。

概念上は次の形である。

```rust
struct AnnotatedBfInstruction {
    site: ProfileSiteId,
    operation: AnnotatedBfOperation,
}

enum AnnotatedBfOperation {
    Move(isize),
    Add(u8),
    Input,
    Output,
    Loop(Vec<AnnotatedBfInstruction>),
}

struct AnnotatedBfProgram {
    instructions: Vec<AnnotatedBfInstruction>,
    sites: ProfileSiteTable,
}
```

profilingを出力しない通常compileでもannotated IRを使ってよいが、profile table構築を無効化できることが
望ましい。どちらの場合も最終的な8種類のBF命令列は同一でなければならない。

### Emission context

`AbiEmitter`は現在のsite stackを持つ。dispatcher、portal、callなどのhelperへ入るとchild siteをpushし、
終了時にpopする。生成された命令にはstack topのsite IDを付ける。

site作成と命令生成を混ぜすぎないため、次の操作を用意する。

```text
with_profile_site(kind, stable_key, attributes, emit)
current_profile_site()
intern_profile_site(parent, kind, stable_key, attributes)
```

同じparentとstable keyを持つsiteはtable内で再利用してよい。source上の個別operationを区別する必要が
ある場合はsource spanまたはlocal ordinalをkeyへ含める。

### Optimizerの規則

profile boundaryはoptimization barrierにしてはならない。profiling有無でBF命令列が変わるのを防ぐため、
peephole optimizerはsiteを付帯情報として扱う。

- 同じsiteの命令を統合した場合はそのsiteを維持する。
- 異なるsiteの命令を統合した場合は、両siteのlowest common ancestorを使用する。
- 命令が完全に相殺または上書きされた場合、その命令のsite rangeも消える。
- loopの`[`と`]`はloop node自身のsiteに属する。
- loop bodyの命令はそれぞれのsiteを維持する。
- native clear/scan/transferへ変換されたloopの実時間はloop nodeのsiteへ帰属する。
- optimizer由来の命令を新設する場合は、元命令のlowest common ancestorまたは専用の
  `optimizer.generated` child siteへ属させる。

lowest common ancestorへ昇格した命令が多い場合はreportに`mixed_provenance_commands`として数え、
attribution精度を確認できるようにする。

## Sidecar profile map

### 主形式

markerなしの`program.bf`と、対応する`program.bfmap.json`を生成する。sidecarはprofiling時だけ必要で、
通常のBF処理系は`program.bf`だけを実行できる。

初期formatはhuman-readableでtoolingを作りやすいJSONとする。大きさが問題になった場合は同じ論理schemaの
binary encodingを追加し、JSONをdebug/export formatとして残す。

### 座標系

rangeはsource byte offsetではなく、BF命令ordinalを使用する。

- `><+-.,[]`のいずれかを1 instructionと数える。
- BF以外のbyteはordinalを進めない。
- ordinalは0始まり。
- rangeは`[start, end)`のhalf-open interval。
- rangeはstart順で重ならない。
- adjacentかつ同一siteのrangeは一つにまとめる。
- すべてのBF命令をちょうど一つのrangeがcoverする。

この座標系により、埋め込みmarkerや通常のBF commentの有無で対応が変わらない。

### Artifact identity

sidecarの取り違えを検出するため、BF以外のbyteを除いた命令列について次を保存する。

- `instruction_count`。
- FNV-1a 64-bit hash。

FNV-1aは暗号学的identityではなく、開発中のartifact取り違えを検出するために使用する。interpreterは
countまたはhashが一致しないmapをerrorとして拒否する。将来、外部から与えられるuntrusted mapを扱う
場合は強いhashへversionを上げる。

### JSON schema version 1

概略は次のとおりである。

```json
{
  "format": "bfc-bf-profile-map",
  "version": 1,
  "bf": {
    "instruction_count": 123456,
    "fnv1a64": "8f4f0d7a0b2c1234"
  },
  "files": [
    { "id": 1, "path": "selfhost/stage2/compiler/02_lexer.bfc" }
  ],
  "sites": [
    {
      "id": 0,
      "parent": null,
      "kind": "artifact",
      "stable_key": "artifact.root",
      "label": "stage2-tests",
      "source": null,
      "attributes": {}
    }
  ],
  "ranges": [
    { "start": 0, "end": 128, "site": 3 },
    { "start": 128, "end": 192, "site": 7 }
  ]
}
```

整数はJSON numberで表すが、hashは16桁のlowercase hexadecimal stringとする。unknown fieldはreaderが
無視してよい。同じmajor `version`内でrequired fieldの意味を変更しない。

## BF埋め込みmarker

### 用途

- BFとprofile情報を一つのstreamで渡す。
- BFC製self-host compilerがsidecar fileを扱えない段階でprofile siteを出力する。
- compiler outputをpipeで直接interpreterへ渡す。
- profile map生成器のdebug。

marker入りartifactは8種類のBF命令列がmarkerなしartifactと完全一致するため、通常のBF interpreterでも
同じ意味で実行できる。ただしfile sizeとparse負荷が増えるのでbaseline measurementには使用しない。

### 安全文字

marker自身とpayloadはASCIIの`><+-.,[]`を一切含んではならない。function名、path、JSONをrawで埋め込まない。
文字列payloadが必要な場合はRFC 4648 base32のuppercase alphabet `A-Z2-7`とpadding `=`でencodeする。

### Version 1 grammar

次のrecordを定義する。

```text
@BFCDBG1;                 stream header
@F0:BASE32PAYLOAD;       source file 0のUTF-8 JSON record
@S42:BASE32PAYLOAD;       site 42のUTF-8 JSON record
@P42;                     以降のBF命令をsite 42へ切替
@P0;                      root siteへ戻す
@ENDDBG;                  metadata recordの終了
```

`BASE32PAYLOAD`にはsidecarのsite objectまたはsource file object一個分に相当するUTF-8 JSONをencodeする。
`@F`は`@S`より前に置く。unknown uppercase recordは末尾`;`まで安全文字だけで構成される場合に限り無視してよい。

source granularityの埋め込みartifactでは`@F` recordでsource file tableも保持し、siteのsource spanを復元する。

interpreterはheaderがない`@P`文字列をprofile markerとして解釈せず、通常の無視されるcommentとして扱う。
headerを認識した後にgrammar違反、duplicate site、unknown site selectionがあればprofile artifact errorとする。
BFの実行自体だけを要求された場合にerrorとするかmarkerを無視するかはCLI optionで選択できるが、profiling
modeでは必ずerrorとする。

### Markerとsidecarの一致

両方が与えられた場合は次を検証する。

- BF命令列のidentityがsidecarと一致する。
- markerから得たsite切替rangeがsidecar rangeと一致する。
- site IDのparent、kind、stable keyが一致する。

不一致時はどちらかを優先せずerrorにする。

## Interpreterの内部表現

### Parse結果

parserはBF sourceを一度走査し、source byte offset、BF命令ordinal、profile site IDを解決しながら直接fast IRを
構築する。raw BF命令ごとの中間配列は作らない。

```text
operation
source_byte_offset
instruction_ordinal
profile_site_id
```

sidecar rangeはordinalが進む順に一度だけ走査して適用し、命令ごとのbinary searchを避ける。これにより巨大な
self-host artifactでもprofile付きparseの空間量をfast IRとsource sizeに抑える。profilingなしではsite IDを
常に0とし、追加処理を最小化する。

### Fast IR

fast IR operationもsite IDを持つ。同じsiteの隣接operationは可能なら`ProfileBlock`へまとめる。

```rust
struct ProfileBlock {
    site: ProfileSiteId,
    instructions: Vec<FastInstruction>,
}
```

generic loop bodyは複数blockを持てる。native clear、scan、linear transferはloop siteに属する一つの
FastInstructionとして扱い、raw/RLE換算metadataは従来どおり保持する。

複数siteのraw operationから一つのnative operationを作る場合は、compiler側と同じlowest common ancestor
規則を用いる。この件数も`mixed_provenance_native_operations`としてreportする。

## Counter profiling

site IDをindexとする`Vec<SiteCounters>`を使用し、実行hot pathで`HashMap`を更新しない。

```text
fast_operations
raw_bf_instructions
rle_instructions
loop_entries
loop_iterations
rle_operations
clear_loops
scan_loops
scan_steps
transfer_loops
transfer_iterations
input_operations
output_operations
pointer_distance
maximum_pointer_observed
```

連続して同じsiteを実行している間はthread-localまたはexecutor-local accumulatorへ加算し、site切替時に
`Vec`へflushしてよい。profilingなしの既存global `RunStats`と合計値が一致しなければならない。

## Sampling profiler

### 方式

実行threadは現在のprofile siteを共有atomicへ公開する。同じsiteの`ProfileBlock`へ入る時だけ更新し、raw BF
命令ごとには更新しない。`u32::MAX`をinactive sentinelとして予約し、execute開始前と終了後はinactiveにする。
samplerはexecute開始barrierを通過してから既定1 ms間隔でmonotonic clockに基づいて現在siteを読み、activeな
siteだけへsample数を加算する。execute終了時はinactiveへの更新後にsamplerを停止してjoinする。

sampling intervalはCLIで変更可能にする。短くすると分解能とoverheadが増え、長くすると短時間siteの誤差が
増える。大きなself-host workloadでは1 msをdefaultとする。

### 集計

siteの推定exclusive timeは次で求める。

```text
site_samples / total_samples * measured_execute_time
```

parentのinclusive timeはdescendantのexclusive sampleを加算する。reportには必ずsample数とintervalを表示し、
sample数が20未満のsiteには`low_confidence`を付ける。

### 制限

- sampler threadのschedulingにより短時間runでは誤差が大きい。
- system loadやCPU migrationの影響を受ける。
- sampling自体がprocessのwall timeを変える。
- sampling runの時間をbaseline性能値に使用しない。
- input/outputは事前にbufferされるため、通常は外部I/O待ちをsiteへ帰属しない。

sampler threadのoverheadが無視できない環境向けに、将来Linuxのprocess CPU timerまたは外部profilerとの連携を
追加してよい。初期versionではportableな実装とcounterの一致を優先する。

`sample` modeはsite別operation counterを更新しない。global `RunStats`は維持するが、site別のexact countが
必要な場合は`counters` modeを使用する。samplingとfull counter更新を同時に行うと、大きなself-host workloadで
samplingの低overheadという目的を失うためである。

## 実行中snapshotとinterrupt

CLIはprofileの有無にかかわらずSIGINTを捕捉し、VM execution threadが安全な位置で最後のsnapshotをstderrへ
出してexit code 130で終了する。signal handler自身はatomic flagの更新だけを行い、allocation、I/O、profile
集計は行わない。`--progress-interval 10s`を指定すると同じ形式を周期的にも出す。
snapshot待ちの間にもう一度SIGINTを受けた場合は即座にexit 130とする。

snapshotにはelapsed、現在siteとその親context、input/output byte数、native／素BF／RLE instruction数、pointer、RSSを
含める。profile付きの場合はsample数またはfast operation数による上位10 siteも含める。実行hot pathでは
16,384 native operationごとにだけ時刻とinterrupt flagを確認し、通常実行への影響を抑える。

## Exact profiler

exact modeは`ProfileBlock`の実行開始と終了でmonotonic clockを読み、elapsed timeをsiteへ加算する。generic loop
では反復ごとに実行されたblockを計測し、native operationではnative operation全体をloop siteへ計上する。

clock read回数、profile block実行回数、計測された合計時間をreportする。blockが短い場合のoverheadが大きいため、
full self-host workloadのdefaultにしない。microbenchmarkでtemplate variant間の相対比較を行う用途とする。

exact modeのreportには次を含める。

- `clock_reads`。
- `profile_block_executions`。
- `measured_execute_time`。
- site別exclusive duration。
- duration合計とexecute timeとの差。

## Public API

既存の`run`、`run_with_stats`、`run_unbounded` APIは互換性のため残す。新しいoption付きAPIを追加する。

```rust
pub struct RunOptions {
    pub unbounded_tape: bool,
    pub collect_stats: bool,
    pub collect_timings: bool,
    pub profile: Option<ProfileOptions>,
}

pub enum ProfileMode {
    Counters,
    Sample { interval: Duration },
    Exact,
}

pub struct ProfileOptions {
    pub map: ProfileMap,
    pub mode: ProfileMode,
}

pub struct Timings {
    pub parse: Duration,
    pub fast_ir_build: Duration,
    pub execute: Duration,
}

pub struct ProfileResult {
    pub sites: Vec<SiteProfile>,
    pub total_samples: u64,
    pub sampling_interval: Option<Duration>,
    pub clock_reads: u64,
}
```

CLI固有のsource readとoutput writeはlibraryの`Timings`へ含めず、CLI側のreport fieldとして追加する。

## CLI

```text
bf-interpreter [options] program.bf

--stats
--timings
--progress-interval 10s
--no-progress
--profile-map PATH
--profile-mode counters|sample|exact
--profile-sample-interval 1ms
--profile-output PATH
--profile-format text|json
--accept-embedded-profile
--unlimited-tape
--disable-rle
```

規則は次のとおりとする。

- `--profile-map`または`--accept-embedded-profile`がprofiling sourceを指定する。
- profile sourceが指定された場合のdefault modeは`counters`。
- `sample`のdefault intervalは1 ms。
- `--profile-output`未指定時、text reportはstderrへ出す。
- BF program outputは従来どおりstdoutへ出し、profile reportと混在させない。
- machine-readable resultはJSONを初期形式とする。
- `--timings`だけではsite provenanceを読み込まない。
- SIGINT時はprofileの有無にかかわらず最後の`bf-progress` snapshotをstderrへ出す。
- `--progress-interval`はprofileなしでも使用できる。profile付きなら現在siteとhot sitesも表示する。
- 純粋なbaselineを取る場合は`--no-progress`でSIGINT pollも無効化できる。

### 素BFの命令数を測る

`--stats`の`executed_instructions`は、実際に通過した`+ - < > [ ] , .`を各1命令として数える。
連続する`++++`は4命令、`>>>>`も4命令。ループbodyは実行回数分、スキップしたbodyは0命令とする。
圧縮BFのrunも展開後の個数で数え、commentとprofile markerは含めない。
全最適化ONでもRLE／transfer等が元のBF実行の命令数を保持するため、命令数削減の評価に低速な素BF実行は必要ない。

```sh
target/release/bf-interpreter --stats program.bf < input
target/release/bf-interpreter --stats --progress-interval 10s program.bf < input
```

progress snapshotとSIGINTの最終snapshotでは同じカウンタを`raw_bf_instructions`として出す。
`rle_instructions`は連続同種命令をまとめた数、`native_operations`はRust側がdispatchしたoperation数で、
それぞれ素BF命令数とは区別する。site別の同じカウンタはprofile `counters` modeでも取得できる。

比較のため実際に1命令ずつ実行する場合は既存の`--disable-rle`を指定する。このフラグは他の最適化も全て無効化する。
`--disable-rle --stats`でも、素BFと仮想的なRLEの両カウンタを保持する。

compiler CLIには次を追加する。

```text
bfc --profile-map-output program.bfmap.json sources...
bfc --cir-input program.cir --profile-map-output program.bfmap.json
bfc --embed-profile sources...
bfc --profile-granularity abi|continuation|instruction|source
```

`--profile-map-output`はsource入力とself-host CIR入力の両方で使用できる。stdoutへBF、指定pathへsidecarを書く。
同じpathやstdoutを両方へ指定することはerrorにする。

## Granularity

profile site数とruntime overheadを制御するため、compilerはgranularityを選択できる。

| granularity | 含むsite |
|---|---|
| `abi` | dispatcher、portal、call/return等のABI templateのみ |
| `continuation` | `abi` + function、continuation |
| `instruction` | `continuation` + FrameInstruction、Terminator |
| `source` | `continuation` + source span leaf、Terminator。ABI siteはsource leafの子として保持 |

defaultは`continuation`とする。最初のbottleneck調査では`abi`または`continuation`を使用し、site切替とmap sizeを
抑える。特定functionを調査するときだけ`instruction`または`source`を使う。

`source`は同じsource spanから生成されたframe instructionを一つのsource siteへまとめる。したがって、巨大な
self-host artifactでもinstruction単位のsiteを百万個以上生成せず、source位置とABI childの対応を維持できる。
source spanを持たない手書きCIRでは、`source`は`instruction`と同じframe-instruction leafへフォールバックする。

将来、include/exclude filterを追加してよい。

## Report

### Text report

少なくとも次を表示する。

```text
artifact
profile mode and overhead metadata
phase timings
global RunStats
profile site tree sorted by estimated exclusive time
top leaf sites
top stable kinds aggregated across instances
mixed/unknown provenance counts
```

各site行には次を含める。

- estimatedまたはexact exclusive time。
- inclusive time。
- total execute timeに対する割合。
- exact modeでclock readなどの計測overheadを除いて比較するため、siteへ帰属できたexclusive time合計に
  対する割合。
- samplesまたはclock reads。
- fast/raw/RLE operation数。
- call countに相当するprofile block entry数。
- source locationがある場合はfile、line、column。

### JSON report

JSON reportにはraw counter、duration nanoseconds、sample count、site table、phase timings、artifact identity、
interpreter build情報を含める。wall time基準と帰属時間基準の割合も便宜上含めるが、割合や表示用丸め値
だけを保存せず、再集計可能な整数値を正とする。

compile間比較toolは`stable_key`とkindで集計し、site IDをjoin keyに使用しない。

## 実時間benchmark protocol

repositoryの公式baselineを更新するときは次を記録する。

- git revision。
- release/debug profile。
- Rust compiler version。
- OS、architecture、CPU model。
- interpreter option。
- ABI versionと`D`。
- input artifact identity。
- input data identity。
- warm-up回数とmeasurement回数。
- 各runの値と中央値。
- peak RSS。

可能であれば同一machineでCPU governorとbackground loadを安定させる。CPU pinningを利用した場合はcommandを
記録する。長いself-host verificationは最低3回、短いmicrobenchmarkはより多く測る。

性能比較表では次を混同しない。

- compilerがBFを生成する時間。
- interpreterがBFをload/parseする時間。
- fast IR build時間。
- BF execute時間。
- self-host compilerが入力programをcompileする時間。
- 生成されたprogramを実行する時間。
- verification script全体のwall time。

## Error handling

次をprofile artifact errorとする。

- unsupported map version。
- BF instruction countまたはhashの不一致。
- rangeの重複、逆順、gap、範囲外。
- unknown site ID。
- site parent cycle。
- duplicate site ID。
- malformed embedded marker。
- unsafe marker payload。
- sidecarとembedded markerの不一致。

profiling artifact errorはBF runtime errorと区別したerror variantにする。profilingを要求していない通常実行では、
BF以外のbyteは従来どおり無視する。

## Correctnessとoverheadの検証

### Artifact invariants

- markerあり/なしのBF 8命令列がbyte-for-byteで一致する。
- annotated/unannotated compileのBF 8命令列が一致する。
- sidecar rangeが全BF命令を一度ずつcoverする。
- sidecar、embedded marker、compiler内annotated IRから得るsite列が一致する。
- optimizer前後で消えた命令を除き、provenanceが規則どおり維持される。

### Interpreter invariants

- profiling有無でprogram outputとruntime errorが一致する。
- site counter合計がglobal `RunStats`と一致する。
- bounded/unbounded tapeで既存のerror offsetを維持する。
- fast IR optimization有無でraw/RLE換算counterが一致する。
- sample/exact modeでもBF semanticsが変化しない。

### Overhead measurement

同じartifactについて次を測る。

1. profilingなし。
2. `counters`。
3. `sample`。
4. `exact`。

reportには1に対するwall time倍率を記載する。初期目標は、大きなself-host workloadで1 ms samplingを15%以内の
overheadに抑えることとする。`counters`はexact countのための高overhead modeとして別に評価する。達成できない
場合もcorrectnessを優先し、baselineとprofiling結果を混同しない。exact modeには一律のoverhead上限を設けない。

2026-09-02の小型continuation workload（3回平均）では`--no-progress` baseline 0.764秒、既定のSIGINT
snapshot待受0.774秒（+1.2%）、`counters` 1.311秒（+71.6%）、1 ms `sample` 0.846秒（+10.7%）だった。
full compiler BFの2 ms `sample`では同じ6秒時点の入力消費がprofileなし1610 bytes、sample 1556 bytesで、
概算overheadは3〜4%だった。

## 導入順序

1. `--timings`とphase timingを追加する。（完了）
2. profile site tableとannotated BF IRを追加する。（完了）
3. serializerからsidecar rangeを生成する。（完了）
4. interpreterがsidecarを検証し、site別counterを収集する。（完了）
5. ABI granularityでcurrent self-host workloadをprofileする。（完了）
6. continuation、instruction、source granularityを追加する。（完了。source loweringはframe instruction／terminatorへbyte spanを搬送する）
7. sampling profilerを追加する。（完了）
8. exact profilerをmicrobenchmarkへ追加する。（完了）
9. embedded numeric markerを追加する。（完了）
10. base32 site dictionaryとself-host compilerからのmarker生成を追加する。
    （Rust compilerのdictionary生成は完了。BFC製compilerからの生成は未実装）
11. profile比較toolと継続的なbaseline保存を追加する。（未実装）

最初の最適化判断には手順5まででも十分な情報が得られる。source-level debuggerに近い機能の完成を待たず、
ABI category別counterとphase timingが利用可能になった時点でdispatcherとportalの調査を開始する。
