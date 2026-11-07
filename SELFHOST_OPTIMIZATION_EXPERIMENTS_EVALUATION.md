# Selfhost 最適化実験の評価

2026-10-30: sizeof／offsetofの本体利用を2案で評価（置換版は未採用）。NodeIdからfield定数25個を導出すると自己入力RLEはnibble OFF＋0.402%／ON＋0.395%、packed nodeのschemaと確保サイズまで導出すると＋0.992%／＋1.065%。両案・両設定で生成compiler BFは基準と全byte一致、native時間の単発差は判定せず。適用可能patchを保存し、Rust直bootstrap維持のため本体は未置換。評価: optimize_logs/SELFHOST_LAYOUT_QUERIES_EVALUATION_20261030.md「本体コードで使った場合の費用」。

2026-10-30: selfhost frontendへsizeof(Type)／offsetof(Type, field)を機能追加。論理cell数・直接field offsetを定数化、256以上はCE、macro/公開CIR対応。nibble ONの自己入力RLE＋1.142%・固定旧入力＋0.305%（旧BF一致）、圧縮BF＋1.241%／展開BF＋0.562%。正常6・不正22例、struct/診断/内部回帰、profile有無の固定点を確認。Rust未変更。評価: optimize_logs/SELFHOST_LAYOUT_QUERIES_EVALUATION_20261030.md。

2026-10-26: selfhost frontendへstruct literalを機能追加。省略fieldゼロ・記述順評価・snapshot・macro/公開CIR対応、Rust実装は未変更。自己入力RLE既定＋2.081%／nibble＋1.885%、固定旧入力＋0.102%で旧BF一致。constructor置換は小幅で本体未採用。3設定と2試作の固定点・正常15/不正15case・内部/診断/名前解決/CIR・workspace tests/fmt/clippy確認。評価: optimize_logs/SELFHOST_STRUCT_LITERAL_EVALUATION_20261026.md。

2026-10-25: 診断位置更新diagnostic_advanceを共有関数へ変更。自己入力RLE1587.74→1369.77億（−13.73%）、nibble ON909.40→799.73億（−12.06%）、圧縮BF−4.57%/−5.92%。同じ旧入力のBF不変・実行RLE−0.188%、frame117維持。8/4cell状態持ち回り等5版比較・固定点・診断/24bit境界/公開CIR・内部test・workspace tests/fmt/clippy確認。構造体版は比較用保存。評価: optimize_logs/SELFHOST_POSITION_STATE_EVALUATION_20261025.md。

2026-10-25: selfhost診断を機能追加として採用。24bit行/byte列、expected/found、名前/関数/phaseと108種類の文面を追加し既存codeを維持。AST位置recordは増やさず、同一旧入力RLE＋2.13%・生成BF完全一致、自己入力RLE＋29.21%・圧縮BF＋9.99%の追加費用を記録。正常BF/CIR・固定点・native/RLE診断・既存診断優先順・内部test・workspace tests/fmt/clippyを確認。評価: optimize_logs/SELFHOST_DIAGNOSTICS_EVALUATION_20261025.md。

2026-10-25: selfhostの既定targetを256KiB左stack＋bit-PCへ変更。nibbleは既定OFFを維持、--disable-left-stackで右stack＋bit、--disable-bit-dispatchで右stack＋byteへ戻せる。旧明示設定との生成BF一致・stage2→3固定点・内部test/公開CIR/容量超過/回帰・workspace tests/fmt/clippyを確認。Rust backendは変更なし。評価: optimize_logs/SELFHOST_DEFAULT_TARGETS_EVALUATION_20261025.md。

2026-10-22: selfhostのcontinuation IDを3cell NodeId viewで一括read/writeし、lowering中のID cache・24bit＋byte専用wide_add_cell・kind直接writeを採用。自己入力bit+nibble RLE815.21億→796.18億（−2.334%）、通常byte1745.90億→1688.39億（−3.294%）、両native op／展開BF／圧縮BFも減少。旧入力生成BF完全一致、4設定memory・固定点・公開CIR・wide各98,304ケース・内部test・fixed・16bit PC/全256bank・fmt/clippy確認。評価: optimize_logs/SELFHOST_ID_BATCH_AND_BYTE_ADD_EVALUATION_20261022.md。

2026-10-20: selfhost保守性の整理を採用。IRレコード操作・用途別field、BF slot／wire packet配置・寿命を独立moduleへ集約し、raw移動本文をmacro共有してconcatの関数名置換を廃止。4構成の同一旧入力生成BFがbyte一致、自己入力RLEはbit+nibble -0.064%／byte +0.530%で小幅差を許容。CIR・16bit PC／座標・内部test・両固定点・fmt/clippy確認。評価: optimize_logs/SELFHOST_RECORD_LAYOUT_REFACTOR_20261020.md。

2026-10-20: selfhost新品arenaの確保時clear省略・cursor一括advance、連続field搬送・dispatcher kind cacheを既定採用。解放時の0保証とreset後のclearを維持。a074870比の自己入力bit+nibble RLE−21.033%／native op−26.656%、byte RLE−21.464%、圧縮BFほぼ同じ、非圧縮RLE−1.552%。4構成・全byte cursor／容量末尾／解放再利用・内部test・CIR・固定点・fmt/clippy確認。評価: optimize_logs/SELFHOST_ARENA_COLD_ALLOCATION_EVALUATION_20261020.md。

2026-10-18: selfhostのvoid CALL_STATEMENTを直接lower_ast_callへ落とし、discarded temporaryと不要なscalar ABI受信を削除。自己入力bit+nibble RLE−1.597%／native op−1.787%、byte RLE−0.380%／native op＋3.850%、BFは両mode減。固定点・全byte・CIR/zero-local・再帰・portal・実RLE端点確認。評価: optimize_logs/SELFHOST_CALL_LIFETIME_EVALUATION_20261018.md。

2026-10-18: Rustの公開CIR consumerでzero-local frameを受理し、selfhostのvoid受信削除で生じる0-cell caller/calleeをpaddingなしで扱えるよう修正。slot/parameter等のboundsは維持、wire変更なし。IR・byte/bit BF・異常参照・CIR input 10 tests／clippy確認。評価: optimize_logs/RUST_CIR_ZERO_FRAME_EVALUATION_20261018.md。

2026-10-18: selfhost bit dispatcherのcode極性を反転してone-first treeをlogical ID昇順へ揃え、list分割scanなしでlive packet headを唯一のelse guardへ共用。等値比較版比RLE−2.39%／nibble−4.14%、native op・BFも減。14bit以上のportalはC128でzero windowを分離、両固定点・16bit portal/live payload・CIR・再帰・RLE counter確認。既存bit flag内で採用。評価: optimize_logs/SELFHOST_RLE_LOOP_EVALUATION_20261018.md。

2026-10-18: selfhostの定数==/!=をowned左temporaryへの即値−K＋Not/Booleanizeへlowerし、右定数のmaterialize/transferを省略（K0は加算もなし）。自己入力bit RLE−0.13%／nibble−0.28%、native opとBFも減、既存CIR展開でwire不変。両固定点・全65,536 pair・公開CIR・RLE端点確認。評価: optimize_logs/SELFHOST_RLE_LOOP_EVALUATION_20261018.md。

2026-10-18: selfhost bit-PCをsaved resume＋zero／free frontier packet共用へ変更し、13bit frame156→116、local/outbox容量200→239、returnとportalのPC copyを撤去。固定旧入力RLE−2.52%／−3.81%、自己入力＋3.79%／＋0.14%・native op−6.01%／−2.32%のため既存flag内で採用、byte既定維持。両固定点・16bit call/return・W255・CIR・RLE counter確認。評価: optimize_logs/SELFHOST_FRONTIER_ABI_EVALUATION_20261018.md。

2026-10-18: selfhostに最大16bit・必要幅だけのcompile-time bit PC／破壊的btree dispatcherを独立`--enable-bit-dispatch`で採用、通常call/returnとportalに対応。nibble自己入力byte1,604.12億→bit1,397.06億RLE（−12.91%）、native op＋12.17%／圧縮BF＋25.13%／frame117→156のため既定OFF。16bit・32,768 entry・両固定点・CIR・RLE counter・clippy確認。評価: optimize_logs/SELFHOST_BIT_DISPATCH_EVALUATION_20261018.md。

2026-10-18: selfhostのbyte/bit PC配置・設定・選択をmode moduleへ分け、concat時に一方だけを選択。未使用emitterの構築費用を除き、既定IR wall中央値16.617→16.615秒を維持、既定の同じ旧入力BFもbyte不変。bit profileはP5／abi.dispatch.bitsで識別。評価: optimize_logs/SELFHOST_BIT_DISPATCH_EVALUATION_20261018.md。

2026-10-18: selfhost portalのpage往復をdigit countdownからの一括ジャンプへ変更し、要求間のzero契約で転送先／request開始時の再clearを省略。countdown dispatcher・16-cell headerを維持。nibble改善込みの自己入力RLEは既定−11.979%／ON−20.225%、両固定点・実stage2生成・境界・RLE counter確認。評価: optimize_logs/SELFHOST_PORTAL_DIGIT_NAVIGATION_EVALUATION_20261018.md。

2026-10-18: selfhost byte portalのhigh countdown到達深さで往復4桁を直接設定し、逐次更新と帰路copyを削除、既定採用。同じ旧入力の最終native op−6.473%、global dispatcher／CIR形式は維持。評価: optimize_logs/SELFHOST_PORTAL_DIGIT_NAVIGATION_EVALUATION_20261018.md。

2026-10-18: selfhostの既存nibble flag内でpage2桁の表現を保持して帰路も同時設定、deadなNEXT_PC 3/4にslot2桁を保持してpage間搬送。通常frame増加なし、圧縮BF＋1.207%、slot追加分のnative op増はflag内へ限定。評価: optimize_logs/SELFHOST_PORTAL_DIGIT_NAVIGATION_EVALUATION_20261018.md。

> 現在のABIはD=16のみをサポートする。以下のD=8への言及は実験当時の記録である。

## 検証済みの採否

| 案 | 判断 | 根拠と制約 |
|---|---|---|
| Rust実験portalの連続packet／source marker slide | 採用（対応する実験portal構成内で既定ON、env `0`で無効化） | stage1展開BF684.83→442.11 MB（−35.442%）、RLE＋0.657%／native op＋2.326%。native各3回中央値30.886→30.950秒（＋0.21%）と実質同等を確認し既定化。callerから共通wireへ直接staging、往路とaggregate帰路を共有。max pointer＋34、stage2 oracle一致、564 tests／clippy、selfhost未移植。[評価](optimize_logs/RUST_PORTAL_PACKET_SLIDE_EVALUATION_20261017.md)。 |
| Rust実験array portalのcaller bit引数・共有搬送 | 採用（実験＋nibble内、既定OFF） | callerでlow/highをbit分解し、helper bufferからarrayへ共有搬送。byte再合成／resolver再分解を省略。6953f5a比RLE-4.029%／展開BF-6.951%、native op＋4.377%。通常caller frame不変、helper＋1chunk・root-only ingress＋1chunk。slide分解はRLE増で非採用、静的countdownを使用。selfhost未変更。[評価](optimize_logs/RUST_ARRAY_PORTAL_CALLER_BITS_EVALUATION_20261013.md)。 |
| Rust実験array portalの16bit index／compact vector搬送 | 採用（実験フラグ内、既定OFF） | resolver到着後だけbyte/digitを一度bit化し、page/帰路をbtree化。countdown深さでbit更新を定数化、既存3chunkを再利用。直前比自己入力RLE−0.917%／三option−2.974%、展開BF−0.654%／−0.525%、frame/pointer不変。native op＋43.16%／＋28.12%のため既定化せず、selfhost未変更。[評価](optimize_logs/RUST_ARRAY_PORTAL_BIT_INDEX_EVALUATION_20261013.md)。 |
| Rustの破壊的選択BFの共通化 | 採用（codegen整理、命令数不変） | bit木とcountdownの骨格のみ共有し、ABI・葉・navigation・範囲外処理・profileは個別に保持。48条件とcompiler byte/bitでBF・profile map・論理/native counter一致、selfhost本体は変更なし。[記録](optimize_logs/RUST_DESTRUCTIVE_SELECTION_REFACTOR_20261011.md)。 |
| Rust dispatcherの疎PC用fallback除去 | 採用（Rust backend整理） | high-byte pageとpage内low byteの非連続表は内部ABIエラー。等値scan・空きcase・専用copy helperを削除し、密なcompilerのbyte/bit BFを旧版と照合。残存fallbackは容量・最適化条件別に記録。[記録](optimize_logs/RUST_DISPATCH_FALLBACK_AUDIT_20261011.md)。 |
| literal専用output_strとcompiler固定文字列の直接出力 | 採用（Rust／selfhost、既定） | 最初のNULまでのliteralを配列初期化・引数copyなしで出力。selfhostは既存zero scratchのdelta更新、Rustはscalar AddConst／Output、公開CIRは互換Set／Output。2f57ce6比の圧縮自己入力全段RLE−1.1765%／native−7.5085%、全ON56.437→52.066秒（各1回）、圧縮BF＋0.7458%／素BF実行＋0.9041%。固定文字列置換だけの共通入力差はnative−55,729（−0.0002644%）で、正確なprofileではdispatcher−18.02億／ほか＋0.91億で、全段native−7.5%の主因はdispatcher PC配置。compressed entry headerもoutput_strへ統一し、旧／新版の生成BFと実行結果一致、native／RLE各24命令減を確認。診断文字列はselfhost136→81 RLE／Rust2741→90。303 unit＋37 CLI／clippy、256 byte・NUL・macro・再帰・scratch／nibble・CFG OFF・実RLE-only／18example／公開CIR・固定点確認。runtime bufferは未対応。[評価](optimize_logs/SELFHOST_LITERAL_STRING_EVALUATION_20261011.md)。 |
| selfhostの定数outputをzero scratchで出力・既知値reset | 採用（既定ON、BF経路） | 即値／const名／lenを既存FRAME_RESTOREから加算・出力・逆加算し、clear loopと専用cellを省略。全256即値の実行RLE66,602→1,319（−98.020%）、同じcompiler入力の生成RLE−0.228%。追加source込み自己入力はRLE＋0.07882%／native−0.17257%、全ON53.301→52.907秒（各1回）。圧縮BF＋0.168%、IR ABBA wall＋3.036%。公開CIR byte不変、内部test／18example／全byte・scratch再利用・portal・call／nibble・CFG OFF／実RLE-only・固定点確認。定数poolは局所比較のみ。[評価](optimize_logs/SELFHOST_CONSTANT_OUTPUT_EVALUATION_20261011.md)。 |
| selfhostの静的local／field／定数添字を直接output | 採用（既定ON、BF・公開CIR共通） | IR_COPYを挟まず元slotから非破壊出力。即値Set、global／動的添字／callの一回評価を維持。17f54d8比の自己入力全段RLE−0.01495%／素BF実行−0.10027%、native＋0.276%／時間52.259→53.204秒（各1回、実時間改善は未確認）。全byte繰り返し出力の実行RLE−66.297%、固定arena／large64の生成RLE−0.984%／−0.353%。圧縮stage2 BF＋0.109%、IR ABBA wall＋2.528%。内部test／18example／副作用・元値保持／再帰／公開CIR／固定点・実RLE-onlyを検証。[評価](optimize_logs/SELFHOST_DIRECT_OUTPUT_EVALUATION_20261011.md)。 |
| selfhost macro宣言索引とglobal配置分類cache | 採用（既定ON、source調整） | parse完了後のNAME_NEXT/TAG索引をmacro検証・展開・semanticで共有、異種衝突の旧検査／unused body・cycle・深さ検証を維持。global tagへ4配置classを記録し、非scalar初期化へ対応。a54ae3c比の最終圧縮全段RLE−0.757%／native−1.555%、全ON53.420→52.871秒（各1回）。arena／large64生成−0.844%／−0.718%、macro32個の入力は−41.998%。圧縮BF＋0.124%／静的命令＋0.014%、IR ABBA wallほぼ不変。local4案は悪化して不採用。内部test／診断順／global境界・初期化／18example・hygiene／公開CIR／fixed point成功。[評価](optimize_logs/SELFHOST_BINDING_MACRO_EVALUATION_20261011.md)。 |
| selfhostの名前・型探索とarena cursor更新 | 採用（既定ON、source調整） | 128 bucket＋named TYPEのCリンク＋allocator in-place advance＋名前remaining loop。5d75f1c比の圧縮全段RLE−10.396%／素BF実行−13.401%／native−8.631%、全ON57.916→53.236秒。arena／large64生成RLE−4.579%／−10.080%、生成BF不変。圧縮BF＋3.505%／静的命令＋4.991%、IR ABBA wall＋5.445%・本体ほぼ不変。NAME9／TYPE18、診断・hygiene・array lengthを維持、末端／型リスト／18example／公開CIR／fixed point成功。[評価](optimize_logs/SELFHOST_NAME_NAVIGATION_EVALUATION_20261011.md)。 |
| selfhost identifier bucketに末尾文字を混ぜる | 採用（既定ON、source調整） | `(length＋last byte) modulo32`、bucket32／NAME9セル維持、全文字照合・reset・hygieneを保護。圧縮全段RLE−13.998%／素BF−20.773%、全ON65.002→59.111秒（各1回）、IR ABBA中央値12.916→12.717秒。arena／large64生成RLE−5.761%／−14.868%、生成BF不変。圧縮BF＋0.438%／素BF＋0.074%、18example／128名前／全長衝突・wrap／診断／公開CIR・fixed point成功。serializerとkeywordは不採用。[評価](optimize_logs/SELFHOST_SPELLING_BUCKET_EVALUATION_20261011.md)。 |
| selfhost宣言名の直接参照とfile-scope衝突検査の索引化 | 採用（既定ON、semantic経路） | parse/展開後のNAME_RECORD NEXT/TAGを再利用、NAME9-cell/frame120維持。同種は最初のpointer、異種衝突は旧検査で診断順を保持。3de7a87比の全段RLE−41.913%／native−35.316%、単独execute99.941→65.013秒（各1回）、IR ABBA中央値14.293→12.738秒。圧縮BF＋1.048%／素BF＋0.056%、fixed point・hello・全example／25衝突・複合エラー／forward/shadow/hygiene／全byte・深さ255／公開CIR確認。固定arena／large64生成RLE−2.560%／−14.806%、小arena nativeは＋2.60%。[評価](optimize_logs/SELFHOST_DECLARATION_INDEX_20261011.md)。 |
| selfhostのマクロを含まない関数のAST展開走査省略 | 採用（既定ON、parser・macro経路） | parserで本文のinvocation有無をFUNCTIONの未使用VALUEへ記録し、展開後0へ戻す。全macro宣言検証は維持。単独の固定arena／large64生成RLE−0.662%／−0.742%。名前表併用の全段RLE−59.152%、stage2/3 byte一致・hello、late/nested／未知macro／unused cycle／公開CIR確認。[評価](optimize_logs/SELFHOST_SOURCE_LOOKUPS_20261011.md)。 |
| selfhost識別子internを32個の長さbucketへ分割 | 採用（既定ON、source調整） | length modulo32で探索範囲を絞り、length＋全文字照合で衝突を処理。bank/page/slotの3 byte配列でstride1、name幅9セル維持、reset・hygieneを保護。走査省略併用で固定arena／large64生成RLE−23.859%／−10.202%、全段RLE−59.152%／native−54.922%、execute223.272→109.411秒（各1回）、IR VM中央値20.314→14.600秒。frame120／圧縮BF＋2.612%／素BF＋2.828%、stage2/3 byte一致・hello・全example／長さ64／衝突／全byte・公開CIR成功。16/65枠とlazy headも比較。[評価](optimize_logs/SELFHOST_SOURCE_LOOKUPS_20261011.md)。 |
| selfhostマクロ展開のkind read再利用 | 採用（既定ON、既存AST経路） | expand_macro_statementの最大4回の同一node_kindを1回へ。固定arena／large64生成RLE−0.1293%／−0.2360%、全段自己入力RLE−0.1287%、nativeほぼ不変（＋0.0021%）。frame120維持、continuation6031→6028、圧縮BF−503 bytes。stage2/3 byte一致・hello、nested/hygiene/place／cycle/error、全byte／深さ255／公開CIR／実RLE-only端点／内部test確認。parser／aggregate cache併用は採用せず。[評価](optimize_logs/SELFHOST_AST_METADATA_CACHE_20261011.md)。 |
| selfhost arena carryのplace macro共通化 | 採用（既定ON、既存macro仕様） | advance/read/writeの3本文をarena_advance_in_place!へ集約。生成stage2 BFはf73ef26とbyte一致、source−913 bytes、自己入力IR VM中央値−0.776%。input sourceを変える全段自己コンパイルのRLE−1.294%、native−0.321%、execute216.409→214.985秒（各1回）、stage2/3 byte一致・hello成功。全byte／caller保存／overflow／公開CIR／実RLE-only／内部testを確認。offsetは更新先にaliasしない安定localを使用。[評価](optimize_logs/SELFHOST_ARENA_ADVANCE_MACRO_20261010.md)。 |
| selfhost計算aggregateのprivate field/index projectionをMove化 | 採用（既定ON、BF・公開CIR共通） | 解放直前の専用base temporaryから選択cellを消費し、user localを保存。拡張回帰fixture RLE−0.7225%、圧縮BF−0.6130%、projectionを使わない固定arenaは不変。入れ子・32-cell array・dirty temp・評価回数・全byte・nibble／公開CIR／実RLE-only counterを確認。[評価](optimize_logs/SELFHOST_PROJECTION_ARENA_INLINE_20261010.md)。 |
| selfhost arena_read/writeのoffset加算をsource展開 | 採用（既定ON、compiler helper） | private NodeId parameterへ直接加算しarena_advanceの引数／3-cell返値搬送を省略。carryはplace macroでadvance/read/writeへ共通化（追補参照）。bank selector／portalは共有。compilerの固定arena生成RLE−8.251%、large64−9.511%、IR VM中央値−1.276%、frame120維持／圧縮BF＋0.067%／通常BF＋0.0011%。全65,536 pair・read/write先・carry／overflow・caller保存・nibble／公開CIR確認、連続getter併用は悪化して不採用。private projection併用の全段RLE−9.592%、native−14.594%、execute254.609→216.409秒（各1回）、stage2/3 byte一致・hello成功。[評価](optimize_logs/SELFHOST_PROJECTION_ARENA_INLINE_20261010.md)。 |
| selfhost静的local単純代入のdirect destination | 採用（既定ON、BF・公開CIR共通） | call／literal／input／静的disjoint source等を直接destinationへloweringし、同一rangeへの自己代入を省略。一般式・重なり・dynamic/global destinationはsnapshot維持。単独arena RLE−1.930%、compiler arena生成−1.617%、併用frame123→120／stage2 BF−0.895%、公開CIR→Rust−2.489%、全段自己入力RLE−0.3814%／native−0.4512%・fixed point成功。全byte・同一localを引数にするcall・nibble・CIR・limits確認。[評価](optimize_logs/SELFHOST_DIRECT_DESTINATION_LOCAL_CONTROL_20261010.md)。 |
| selfhost局所if/whileのBoolean化省略 | 採用（既定ON、BF・公開CIR共通） | 非zero条件を直接LOCAL_OPEN/CLOSEへ渡しbody入口clearを維持。一般Branch／短絡式は変更なし。局所kernel RLE−0.4666%、1,736実行とCIR・全byte／else／入れ子／temp再利用・実RLE-only counterを確認。arena/large64生成BFは単独では不変。[評価](optimize_logs/SELFHOST_DIRECT_DESTINATION_LOCAL_CONTROL_20261010.md)。 |
| selfhost静的local代入の所有snapshotをMove化 | 採用（既定ON、BF・公開CIR共通） | 解放直前temporaryからの保存copyを破壊的配送へ。公開CIRは既存Set＋Addへ展開。arena RLE−3.273%、compilerのarena生成−1.132%、stage2 BF−0.946%、自己入力IR VMほぼ不変。self/aggregate代入・source保存・再帰・nibble・CIRを照合。[評価](optimize_logs/SELFHOST_DEADLINE_LOOP_20261010.md)。 |
| selfhostのbounded SLIDE nibble increment | 採用（既存nibble flag内、既定OFF） | 4 bitの左右zero guardでincrementし、右guard経由でhigh carry。frame幅不変、flag ONのstatic scratchだけ6→7 cells。arena nibble有効でRLE−0.961%、native−4.942%、圧縮BF−1.913%。全byte・dirty guard・再帰・両flagの実stage2・RLE-only counter・出力形式を照合。通常BFと公開CIR不変、IR VMに明らかな悪化なし。[評価](optimize_logs/SELFHOST_DEADLINE_LOOP_20261010.md)。 |
| selfhostの静的local returnを直接payloadへ | 採用（既定ON、BF・公開CIR共通） | localの名前・固定field/indexをReturnへ直接渡し保存temporaryを省略。2c9f57c比arena RLE−3.675%、compilerのarena生成RLE−3.797%、公開CIR→Rust−1.136%、IR VM20.8秒を維持。global／動的place／計算式は従来materialize。全byte・field/index・fallback・再帰・nibble・CIR・limitsを照合、wire追加なし。[評価](optimize_logs/SELFHOST_DEADLINE_LOOP_20261010.md)。 |
| selfhostのcallee header／caller inboxの既知zero | 採用（既定ON、BF backend） | 空きframeのActive・PCはAddだけで設定し、resumeで消費済みValue/outboxへの配送前clearを省略。d817ceb比arena RLE−0.04618%、生成stage2 BF−2.492%、IR VM約21秒。深さ255相互再帰・返値長・global保存・nibble・再帰portal・CIRを照合。return全域cleanupは維持。[評価](optimize_logs/SELFHOST_DEADLINE_LOOP_20261010.md)。 |
| selfhostの逆順SLIDE比較でswap省略 | 採用（既定ON、BF backend） | operand順とresult destinationを指定し、`>`／`<=`前の3 transferを除去。全65,536 pairの四比較kernelでRLE−13.252%、圧縮BF−5.36%。arenaは不変、compilerのarena生成RLE−0.080%、IR VM約21秒。逆順result・scratch・alias・実RLE-onlyを照合、frame幅・公開CIR不変。[評価](optimize_logs/SELFHOST_DEADLINE_LOOP_20261010.md)。 |
| selfhostのValue/outbox受信move | 採用（既定ON、BF backend） | resumeで一度だけ読む返値を所有temporaryへ消費し、保存・復元を省略。cfaa654比arena RLE単独−3.334%、call前clear省略併用−3.636%。深さ255の相互再帰・重複・global保存・32セル配列・nibble・CIR・実RLE-onlyを確認。公開CIR byte不変、stage3全段未測定。[評価](optimize_logs/SELFHOST_RECEIVE_ZERO_FRAME_EVALUATION_20261010.md)。 |
| selfhostのcall前全域clear省略 | 採用（既定ON、BF backend） | 初回tape0／return全域cleanup／portalが空きframeを汚さない契約により省略。cfaa654比arena RLE単独−0.302%、受信move併用−3.636%、生成stage2 BF−40.995%、全ON kernel execute中央値−6.759%、自己入力IR VM約21秒。frame幅維持、再帰portal・301関数・255-cell frameを検証。return cleanupは維持、stage3全段未測定。[評価](optimize_logs/SELFHOST_RECEIVE_ZERO_FRAME_EVALUATION_20261010.md)。 |
| selfhostの引数snapshotを消費するcall搬送 | 採用（既定ON、BF backend） | 独立した所有temporaryをcalleeへmoveし、source保存・復元を省略。113f140比arena RLE単独−8.69%、直接return併用−13.19%、生成stage2 BF−4.87%、自己入力--run-ir約21秒を維持。重複・後続global変更・再帰・32セル配列・nibble・公開CIR・実RLE-only端点を検証。wire/ABI不変、stage3全段未測定。[評価](optimize_logs/SELFHOST_CALL_RETURN_MOVES_EVALUATION_20261010.md)。 |
| selfhostのlocal返値をcallerへ直接消費 | 採用（既定ON、BF backend） | local→FRAME_VALUE→callerの中継・保存copyを除去。113f140比arena RLE単独−4.51%、call併用−13.19%。scalar／aggregate／global返値・再帰・source保存を検証。戻りPC・全frame cleanupを維持し、受信側Value/outboxの保存copyは残る。公開CIR生成物はbyte不変、stage3全段未測定。[評価](optimize_logs/SELFHOST_CALL_RETURN_MOVES_EVALUATION_20261010.md)。 |
| selfhostのknown-zero low／stride1 offset | 採用（既定ON、BF・公開CIR共通） | projection間でlow=0を証明し、byte indexを所有temporaryから直接IR_ADDで加算。arena RLE79.10→28.43億（−64.06%）、公開CIR→Rust60.79→9.95億（−83.64%）。unknown low／他strideは従来carry、ABI・wire形式不変、自己入力--run-ir約21〜22秒。全byte／nested／field carry／call／CIR／nibble／RLE-onlyを検証、stage3全段未測定。[評価](optimize_logs/SELFHOST_OFFSET_COMPARE_ADOPTION_20261010.md)。 |
| selfhostのSLIDE大小比較 | 採用（既定ON、frame拡張なし） | scratch 11〜14へoperandを一度だけ消費し、二つの出口をzeroへ合わせてboolを返す。zero-low採用後arena RLE28.43→26.29億（追加−7.53%）、圧縮BF微減、--run-irに明らかな悪化なし。四関係・dirty scratch・離れたoperand・aliasを全pair、RLE-only端点も検証。早期終了できたゼロpairの局所悪化は残る、公開CIR比較は不変、stage3全段未測定。[評価](optimize_logs/SELFHOST_OFFSET_COMPARE_ADOPTION_20261010.md)。 |
| Rust CIR版3／weight256の既定化 | 採用（既定ON、selfhost未移植） | 閉じたcallee・末尾wrapperと再帰SCC停止点を割り当て前CIRで展開、B1 root増大を棄却。従来の汎用方式は`--enable-generic-function-inline`で選択。自己入力stage1→stage2の論理RLE−16.55%、native126.972秒（従来127.280秒）、Rust生成込み137.382秒、IR VMとstage2 byte一致。nibble等3optionは既定OFF、identity v7へ更新。[評価](optimize_logs/CIR_FORWARDING_DEFAULT_EVALUATION_20261009.md)。 |
| Rust regionの単一終端selector省略／非末尾wrapper／entry prefix | 検証ブランチ更新（selectorは既定ON、他は既定OFF、selfhost未移植） | 版3/weight256・三option比compiler RLEはselector−0.00346%／非末尾wrapper＋1.22539%／live prefix＋3.44948%。selectorは圧縮BF−0.10664%、frame/dispatch先不変。wrapperはroot非増大でもdispatcher費用増、prefixはcopy減より引数搬送等の増加が大きく既定化しない。小prefix相殺例はp=255でRLE−8.00%。481テスト・CLI native/RLE-only4,224実行・公開CIR48条件・fmt/clippy成功。[評価](optimize_logs/REGION_CANDIDATES_EVALUATION_20261009.md)。 |
| Rust割り当て前inlineの末尾wrapper・再帰SCC停止点 | 検証ブランチ更新（既定OFF、selfhost未移植） | `BFC_EVAL_CLOSED_INLINE=3`でscalar/void結果をそのまま返すwrapperを展開し、内側Callのresult/resumeを既存callerへ転送。各再帰SCCの代表を残し他メンバーを条件付き展開。weight256／三optionの既定inline比compiler RLE−3.5663%／素BF−21.2524%／圧縮BF＋15.8537%、dispatch先2,617→2,406、arena RLE−0.9119%。weight128はRLE＋3.3890%だが圧縮BF−27.0457%。非末尾再帰・aggregate返値は対象外。474テスト・CLI native/RLE-only1,728実行・全256入力SCC・旧経路10artifact／公開CIR48artifact一致・fmt/clippy成功。[評価](optimize_logs/FORWARDING_INLINE_SCC_EVALUATION_20261009.md)。 |
| Rustの中断しないcalleeの割り当て前inline | 検証ブランチ更新（既定OFF、selfhost未移植） | `BFC_EVAL_CLOSED_INLINE=2`／weight128でCall・portalのないcalleeだけをvirtual CIRへ取り込み、計算グラフ・DSE・allocationを実行。関数inline OFF基準比compiler RLE−27.07%／圧縮BF−7.54%、arena RLE−19.63%／圧縮BF−2.37%、compiler dispatch先3,555→2,652。既定の汎用inline比ではcompiler RLE＋16.79%で代替未達。weight無制限のBF約6倍増を記録し上限を導入。全256byteの相殺fixture・CLI native/RLE-only640実行・467テスト・fmt/clippy・公開CIR96artifact不変を確認。[評価](optimize_logs/CLOSED_CALLEE_INLINE_EVALUATION_20261009.md)。 |
| Rust共有call regionのscalar引数共有・header初期化省略 | 検証ブランチ更新（既定OFF、selfhost未移植） | `BFC_EVAL_DIRECT_BINDINGS=1`で閉じた固定calleeの未変更parameterをcallerセルへ結び付け、全帰路が直接実行される場合はheader初期化を省略。従来の展開候補に限定したa51fb60比compiler RLE−0.04125%／圧縮BF−1.08455%、arena RLE不変／圧縮BF−2.40606%。書き込みまで共有する版2はRLE＋0.24005%で比較用のみ。dispatch ID集合不変、native/RLE-only9,280実行・公開CIR96条件・460テスト・fmt/clippy成功。固定storage予約は維持、全段／実時間未測定。[評価](optimize_logs/DIRECT_PARAMETER_BINDINGS_EVALUATION_20261009.md)。 |
| Rust共有continuation call展開のPC・返値・帰路上限削減 | 検証ブランチ更新（既定OFF、selfhost未移植） | `experiment/shared-call-regions`でentry PC・既知returnのPC transfer・閉じたentryのReturnPC保存を省略し、固定callerへの返値直書きと帰路の独立上限を追加。同じ入口上限2,048・深さ4の前試作比compiler論理RLE−6.12%／arena−5.88%、圧縮BF＋6.43%／＋17.17%。関数inline OFF基準比compiler−12.22%だが既定inlineの代替性能には未到達。dispatch先3,555／128を維持、CLI1,440実行・公開CIR48条件・455テスト・fmt/clippy成功。[評価](optimize_logs/DIRECT_CALL_PC_RETURN_EVALUATION_20261009.md)。 |
| Rustのglobal context別自動inline予算 | 採用（source経路、既定ON） | 前回truth guard採用tree比で自己入力の論理RLE−3.6711%／native op−7.1613%、次段BF 3,976,080 bytes完全一致。global関数ごとに初期IR weight×8・最低1,024の予算を持ち、動的callerは共有予算、frame増大禁止は維持。large64併用RLE−3.2594%／生成compiler圧縮BF＋12.5034%・素BF＋25.8867%、小入力の後退あり。frame増大版と二段階版は不採用。450テスト・fmt/clippy、production4artifact一致。selfhost未移植、stage2→stage3／RLE-only全段未測定。[評価](optimize_logs/GLOBAL_CONTEXT_INLINE_BUDGET_EVALUATION_20261009.md)。 |
| Rust固定truth bank・小aggregate padding・固定region slide | 採用（既存直接比較フラグ内） | 97f51c1比compiler併用RLE−1.2869%／arena−4.2361%、compiler素BF＋0.3382%／圧縮＋0.0762%。通常BF不変。固定scalarへのprivate guard予約とn=1〜5の静的local aggregate paddingを使い、frame portal対象は除外。inline緩和はcompiler約40%悪化で不採用。448テスト・公開CIR48条件・実RLE-only counter・fmt/clippy確認。selfhost未移植／全段未測定。[評価](optimize_logs/FIXED_TRUTH_GUARDS_EVALUATION_20261009.md)。 |
| Rust固定global contextの既定化 | 採用（既定ON） | 12ac995の共有portal・兄弟storage共有を含む閉じた非再帰global関数群の固定配置を、source／公開CIR／APIの既定に変更。従来動的ABIとの全ON native交互5組のexecute中央値はcompiler通常−9.42%（1.069→0.969秒）／三option−38.81%、arena通常−4.19%／三option−51.22%。三optionは既定OFFを維持。`--disable-static-frames`で動的ABI、旧experimental名は互換alias。容量／hidden ID不足時は動的方式へ再計画。444テスト・fmt/clippy・公開CIR48条件・旧経路8artifactの同一性確認。selfhost未移植、全段時間未測定。[評価](optimize_logs/GLOBAL_CONTEXT_DEFAULT_EVALUATION_20261009.md)。 |
| Rust experimental固定contextのportal request/return共有 | experimental更新（既定OFF） | 関数・global・load/store別の共有returnでABI Valueまで配送し、site別resumeは局所配送だけにする。複数leafの往路も共有、単一leafはinline。8033312比compiler三option ONで素BF−47.45%、圧縮BF−0.59%、RLE＋4.17%、全ON execute交互5組中央値＋6.47%。通常ABI比は素BF＋3.66%、RLE−17.17%。arena三option ONは素BF−52.31%／RLE＋6.05%。442テスト・実RLE-onlyのpage境界batch／再帰caller・公開CIR24条件・通常ABI4artifact byte一致・fmt/clippy。selfhost未移植、stage2/3未測定。[評価](optimize_logs/GLOBAL_CONTEXT_SHARED_PORTAL_EVALUATION_20261008.md)。 |
| Rust experimental固定contextの近接配置・cleanup共通化・兄弟frame共有 | experimental更新（既定OFF） | 小globals／scratchをanchor隣へ戻し、local cleanupをreturn側へ移し、祖先と子孫を分離して兄弟のframe＋private返値bufferを共有。735f1fe比compiler三option ONで固定領域22,923→1,145セル、素BF−33.56%、圧縮BF−13.16%、RLE／native op完全一致。通常ABI比の素BF増加を1.97倍へ縮め、RLE−20.48%を維持。440テスト・実RLE-only diamond回帰・公開CIR24条件・通常ABI4artifact byte一致・fmt/clippy。selfhost未移植、stage2/3未測定。[評価](optimize_logs/GLOBAL_CONTEXT_LAYOUT_EVALUATION_20261008.md)。 |
| Rust experimental固定contextの生成量削減 | experimental更新（既定OFF） | 固定portal PC定数設定・callee近傍scratch・逆順配置・void/aggregateの既知0 Value配送省略。d3f8636比compiler三option ONで素BF−30.96%、圧縮BF−4.40%、RLE−0.84%。全ON execute中央値＋1.89%で時間短縮は未確認。逆順はarena素BF＋0.095%、callee優先は不採用。438テスト・公開CIR24条件・通常ABI4artifact byte一致・fmt/clippy確認。selfhost未移植、stage2/3未測定。[評価](optimize_logs/GLOBAL_CONTEXT_SIZE_EVALUATION_20261008.md)。 |
| Rust experimentalのcall/return nibble・Anchor16併用・固定context直接比較 | experimental更新（既定OFF、既存option内） | S→G引数とG→S返値を分解しlive/重複引数を保存、global引数はstatic側でcopy。bankを固定領域の後ろへ移し併用可能にし、固定contextでも比較guardを実使用。同じ三optionの通常ABI比compiler large64 RLE−19.81%、全ON execute交互5組中央値−43.32%だが圧縮BF＋65.97%・素BF4.30倍。437テスト・24公開CIR条件・実RLE-only counter照合・fmt/clippy確認。配置の費用判定・selfhost移植・全段測定は未実施。[評価](optimize_logs/GLOBAL_CONTEXT_STATIC_FRAMES_EVALUATION_20261008.md)。 |
| Rust experimental固定frameのglobal context化と直接返値配送 | experimental更新（既定OFF） | 閉じた非再帰globalアクセス関数群を固定配置し、共通return inboxを廃止、caller専用resumeで配送。通常ABIのBF不変。arena RLE通常−56.36%・圧縮BF＋2.41%だが素BF2.45倍、compilerは通常RLE−58.06%／nibble＋直接比較時＋39.06%、全ON execute中央値−16.16%／−50.16%。旧flag比RLE悪化も記録。435テスト・公開CIR・counter照合・fmt/clippy、selfhost未移植・全段未測定。[評価](optimize_logs/GLOBAL_CONTEXT_STATIC_FRAMES_EVALUATION_20261008.md)。 |
| Rustの小さい定数strideによるword offset計算 | 採用（既定ON、係数2〜8） | inline後にlowの定数倍Transfer＋最大8 carry閾値へ置換し、0と最初の閾値未満をskip。公開binary CIR対応、unknown low／9以上／alias／生存scratchは汎用経路。4e60088比NodeId[256] wholeのRLE通常−89.76%／併用−86.09%、圧縮BF＋0.41%／＋0.30%。固定compilerはほぼ横ばい（併用large64＋0.0524%）、selfhost未移植・全段未測定。432テスト・全byte・公開CIR・counter・fmt/clippy確認。[記録](optimize_logs/SMALL_SCALED_OFFSET_EVALUATION_20261007.md)。 |
| Rust global portalのcaller復帰PC保持＋局所global復帰選択 | 採用（既定ON） | 4 PC byteのglobal搬送を省き、共有accessor末尾の局所表でcallerへ戻る。route16cells・CIR・inline判断を維持、固定frame／257globals／hidden ID不足は汎用経路。基準40bf36bのlarge64 RLE通常−7.3623%／併用−3.8526%、素BF−28.0017%／−28.3590%、圧縮BF＋1.9676%／＋1.4560%、native op＋8.4771%／−5.9192%。全ON execute交互5組の中央値は通常−1.32%（範囲重なり）／併用−7.68%。425テスト・fmt/clippy・公開CIR28条件・全256global番号を検証。別dispatch復帰／accessor全面複製は撤回、selfhost未移植・全段未測定。[記録](optimize_logs/GLOBAL_PORTAL_PC_EVALUATION_20261007.md)。 |
| Rust global portal offset highのnibble搬送 | 採用（既存nibbleフラグ内） | 既存route scratchでhighも2桁に分解し、大arenaの値依存往復を抑える。PC保持単独比large64 RLE−4.6941%／medium＋0.3791%、native＋0.5353%、素BF＋13.7260%。今回全体では基準40bf36b比併用large64 RLE−8.3658%、scan−39.6058%、素BF−18.5256%、圧縮BF＋1.7360%、native−5.4156%、全ON execute交互5組中央値−6.8802%。通常BFはPC保持単独とbyte不変。全byte輸送・profile・425テスト・fmt/clippy・公開CIR28条件を確認、selfhost未移植・全段未測定。[記録](optimize_logs/GLOBAL_PORTAL_PC_EVALUATION_20261007.md)。 |
| Rustのregion分岐条件のslide消費 | 採用（既存直接比較フラグ内） | private比較guardを持つconditionで分岐を開始し、body後はflag=0で閉じて`>[>]`で位置を合わせ、専用then gateへの退避moveを省く。条件slotの後継再利用・入れ子guard再利用を保護し、frame幅追加なし。基準fb7e184のlarge64併用RLE−0.03782%、transfer反復−214,244、native op−187,422、圧縮BF−9,474 bytes（−0.24860%）。通常BF／counter不変。全byte・soft cycle・全ON/RLE-only論理counter・公開CIR28条件・424テスト・fmt/clippy確認、実時間／全段未測定・selfhost未移植。[記録](optimize_logs/BRANCH_SLIDE_EVALUATION_20261007.md)。 |
| RustのCFG境界を越えるcall引数／returnのcopy参照 | 採用（既定ON） | caller localの未変更sourceを合流・loop・call/portal resume越えで追跡し、scalar／連続16field以下のstaging copyをDSE。globals・ABIセル・書込み・破壊的guardを保護、sourceと公開binary CIRに適用、inline判断は維持。基準66959e5のlarge64 RLE通常−1.2452%／nibble＋直接比較＋Anchor16−0.8105%、transfer反復−2,456,979／−2,470,759、native op−0.2823%／−0.0938%、圧縮BF−1.1623%／−1.0371%。広いbody/portal forwardはscan増で撤回。全byte差分・公開CIR28条件・424テスト・fmt/clippy確認、実時間／全段未測定・selfhost未移植。[記録](optimize_logs/BOUNDARY_COPY_EVALUATION_20261007.md)。 |
| Rustの静的local aggregateのfield分解・寿命・配置 | 採用（既定ON） | 16cells以下でportal・aggregate ABIを使わないlocal regionをscalarへ分解し、dead field書込みと中間計算を除去、graphと割当を適用。全field copyでの完全上書きを認識し、inline判断後のみ分解。基準c47d7f6のlarge64 RLEは通常−9.2283%／nibble＋直接比較＋Anchor16−0.9777%、transfer反復−245,900／−322,404、native op＋1.4958%／＋0.6055%、圧縮BF＋0.7537%／＋0.4908%（展開量は減少）。全ON execute中央値は通常＋2.97%／併用＋0.365%、時間短縮未確認。420テスト・fmt/clippy・公開CIR28条件成功。frame幅だけのfallbackは併用RLE悪化で撤回、selfhost未移植・全段未測定。[記録](optimize_logs/AGGREGATE_FIELDS_EVALUATION_20261007.md)。 |
| Rustの直後aggregate returnへのsource直接搬送 | 採用（既定ON） | FrameへのAggregateCopy／公開binary CIRのCopyOutbox leaf列が直後returnでだけ使われる場合、中継copyを省く。部分範囲・self-copyに対応し、source変更・hole・重複・同regionの重なりでは従来経路。CIR/frame/inline判断を変えず、region/direct/fixedで共通適用。基準46779faのlarge64でtransfer反復−103,298、論理RLEは通常−0.002556%／nibble＋直接比較＋Anchor16−0.014807%、native−12,404、圧縮BF−1,987 bytes。graphへのaggregate拡張三案は悪化して撤回。417テスト・fmt/clippy・公開CIR28条件・全byte differentialを確認。実時間・全段時間未測定、selfhost未移植。[記録](optimize_logs/AGGREGATE_COPY_EVALUATION_20261007.md)。 |
| Rust page往復selectorの直接設定 | 採用（既定ON） | high byteを消費するcountdownの到達levelで往復4桁を一度だけ設定し、各levelの桁更新と帰路copyを除去。ABI/frame/scratch追加なし。基準b598b4dのlarge64でtransfer反復−1,975,459、論理RLEは通常−0.06391%／nibble＋直接比較＋Anchor16−0.36912%、native−2.40530%／−0.95804%。圧縮BF＋10,620 bytes（＋0.31%／＋0.28%）、通常BF＋31,314命令（＋0.0044%／＋0.0037%）。全ON execute各5組の中央値は通常0.943→0.922秒／併用1.850→1.811秒（約−2%、範囲は重なる）。全256値・dirty scratch・65536-cell page境界・固定frame・公開CIR28条件、415テスト・fmt/clippy確認。selfhost未移植・全段時間未測定。[記録](optimize_logs/PAGE_SELECTOR_EVALUATION_20261007.md)。 |
| Rustの定数等値判定・portal high判定のslide化 | 採用（定数比較は既存直接比較フラグ内、portalは既定ON） | 生存Frame sourceを一時調整して既存guardで判定しbody前に復元、portalはhighを保存して隣接scratchで直接判定。frame/scratch追加なし。基準83adfabのlarge64で論理RLEは通常−0.2269%、nibble＋直接比較＋Anchor16で−1.3733%（portal単独−1.2953%、定数比較単独−0.0780%）。併用のnative−0.1064%、圧縮BF−0.0696%、通常BF−0.0467%。全ON execute各5組の中央値は通常＋0.1087%／併用＋0.2362%で改善未確認。全byte/value pair・guard・alias・公開CIR28条件、413テスト・fmt/clippyを確認。selfhost未移植・全段時間未測定。[記録](optimize_logs/RUST_SLIDE_TRUTH_ADOPTION_20261007.md)。 |
| Rustのnibble byte分解をslide型incrementへ置換 | 採用（既存nibbleフラグ内） | route要求・global copy・portal返値の旧bit→carry退避を`[>]++[-<]`で置換し、既存9-cell scratchを維持。固定compilerのlarge64・nibble＋直接比較＋Anchor16でRLE op−5.01%、native op−13.69%、圧縮BF−3.16%；全ON execute中央値（各5回）は1.951→1.783秒（−8.61%）。255の分解＋packは5,559→3,846 RLE命令、通常設定のBFはbyte不変。全256値・guard・再帰・公開CIR、410テスト・fmt/clippyを確認。selfhost移植・stage3全段時間は未測定。[記録](optimize_logs/OFFSET_SLIDE_EVALUATION_20261007.md)。 |
| Rustのglobal portal返値nibble搬送 | 採用（既存nibbleフラグ内） | 返値を消費して既存static scratchで2桁搬送。固定compilerのlarge64・nibble＋直接比較＋Anchor16で単独RLE op−5.53%、native op＋1.42%、圧縮BF＋0.433%。source/scratchのゼロ、全256値・再帰・複数leaf・公開CIRを照合。通常設定のBFは不変。409テスト・fmt/clippy成功、stage3時間未測定。[記録](optimize_logs/PORTAL_RETURN_OFFSET_EVALUATION_20261006.md)。 |
| Rustのportal offset field直接参照 | 採用（既定ON） | single-cell Globalアクセス直前の死んだfield→temporary Copyを除去し、aliasしないfieldをbackendで消費。native・公開binary CIRの両経路。固定compilerの32 continuationで64 Copy除去、通常large64のRLE op−0.548%、native op−0.352%。返値nibbleとの併用は基準比RLE−8.27%、native＋1.30%、圧縮BF＋0.40%、素BF＋0.0103%。live値・payload/Frame alias・コピー依存を保護。NodeId 3field共有は素BF＋35.74%等のため未採用。409テスト・fmt/clippy成功。[記録](optimize_logs/PORTAL_RETURN_OFFSET_EVALUATION_20261006.md)。 |
| Rustの保存carrierへのscalar値配置引継ぎ | 採用（既定ON） | graph後の`Transfer B→…,T; Copy T→B`に限定して復元先を新しい論理slotにし、後続の読み書きをcarrierへ向ける。比較/borrow/制御guardは固定、CFG境界ではlive値だけ元へ戻す。native・公開binary CIRに適用し、追加DSEと割当後の自己Copy除去を行う。小例のRLE op−19〜22%；固定compilerでは通常large64−0.00177%、nibble＋直接比較＋Anchor16−0.00921%で、削減は追加DSEだけと同程度。定義全般・Copy全般を分ける版は採用しない。本体のBF・全counter・出力は試作に一致、402テスト・fmt/clippyを確認。selfhost未移植・全段時間未測定。[記録](optimize_logs/VALUE_PLACEMENT_EVALUATION_20261006.md)。 |
| Rustの局所計算グラフによるscalar搬送再構成 | 採用（既定ON） | Frame scalar/static fieldのCopy・定数・加減算を区間全体で追跡し、相殺とfan-outを集約。source・公開binary CIRの両経路。固定compilerのmedium/large64で論理RLE opは通常−3.12%/−2.40%、nibble＋直接比較＋Anchor16で−10.61%/−11.03%；inline固定でもlarge64−11.00%。併用の圧縮BF量−2.74%、native op−0.69%、Rust生成中央値＋2.88%。128命令/16項の上限とscratch再利用を保持。本体のBF・counter・出力は試作に一致、399テスト・fmt/clippyを確認。selfhost未移植・全段時間未測定。[記録](optimize_logs/COMPUTATION_GRAPH_EVALUATION_20261006.md)。 |
| Rustの隣接定数Transfer畳み込み | 採用（既定ON） | localのSet→Transferをsource=0とwrap付きAddConstへ置換する軽いCIRパス。source・公開binary CIRの両経路、構造化bodyに適用。portal最適化採用後の固定compiler BFで、medium/large64の論理RLE opは通常−0.254%/−0.082%、nibble＋直接比較＋Anchor16で−0.934%/−0.371%。併用の圧縮BF量−0.854%。全256定数・fan-out・wrap・公開CIR 12条件・profile・393テスト・fmt/clippyを確認。selfhostには未移植。[記録](optimize_logs/RUST_CONSTANT_TRANSFER_TRUTH_COPY_20261006.md)。 |
| Rustの分岐用copyを既存guardで非破壊判定 | 採用（直接比較フラグ内） | 直後の構造化Branchが消費するFrame→Frameの保存copyのみ。比較slotの既存guardを再利用し、frame幅を追加しない。定数Transfer単独から併用のmedium/large64でRLE−1.232%/−0.175%、両変更の合計はportal採用後比−2.155%/−0.545%。圧縮BF量−1.121%、native opは＋0.154%/＋0.029%。default・flat aggregate・固定frame・死ぬsourceは従来経路。全byte・入れ子・guard再利用・自己copy・condition上書きを照合。native実時間・全段時間は未測定。[記録](optimize_logs/RUST_CONSTANT_TRANSFER_TRUTH_COPY_20261006.md)。 |
| Rustのportal最終使用消費＋page digit一括jump | 採用（既定ON） | 死ぬFrame scalar添字・store値とprivate bufferを消費し、page間搬送を共有accessorの定数距離jumpへ変更。配列幅で分岐表を縮め、表外はwalkへ戻す。寿命最適化採用後の固定compiler BFでmedium/large64の論理RLE opは通常−3.60%/−4.50%、nibble＋直接比較＋Anchor16で−12.08%/−17.60%。large64の全ON execute中央値（各3組）は通常1.048→1.007秒、併用2.229→2.183秒。併用の素BF量＋3.11%、圧縮量＋0.092%。公開CIR 12条件・profile・390テスト・fmt/clippyを確認。selfhost移植・全段時間は未測定。[取り込み記録](optimize_logs/RUST_PORTAL_TRANSFER_ADOPTION_20261006.md)。 |
| Rustの寿命に基づくcopy保存省略＋全体aggregate copyの領域共有 | 採用（既定ON） | scalar/aggregate copy・call引数・returnで死んだlocalを消費し、同幅の全体コピーを安全に共有。global・部分的なlive値・重複引数は保存。固定compiler BFのmedium/large64で通常設定の論理RLE op−20.09%/−21.32%、native op−21.32%/−26.04%、全ON execute中央値（各3回）−18.93%/−22.50%、BF量−18.58%。nibble＋直接比較＋Anchor16でもRLE−38.98%/−41.63%で試作と全counter一致。公開CIR・profile/embedded・388テスト・clippyを確認。加算の並び専用変換は採用しない。selfhostへの移植・全段時間は未検証。[取り込み記録](optimize_logs/RUST_LIFETIME_COPY_ADOPTION_20261006.md)。 |
| Rustの比較slot限定直接比較＋Anchor16 | 採用（独立フラグ・既定OFF） | `--enable-inplace-compare`/`--enable-anchor-bank`、nibbleと併用可。同じCIRのmedium/large64で併用の論理RLE opは通常56.40%/61.65%、nibble35.63%/45.90%減、通常BF量は2.47%/2.01%増。全ONのnative時間は悪化。公開CIRにはAnchor16を適用し、flat aggregateの直接比較は従来方式。全byte pair・alias・再帰位相・配列/call・出力形式・容量境界を検証。[本体取り込み](optimize_logs/RUST_COMPARE_ANCHOR_ADOPTION_20261005.md)。 |
| selfhostの選択式nibble搬送 | 採用（既定OFF） | concatの`--enable-nibble-transfer`でglobal copy・portal offset low/payloadを分解。frame幅を保ち、static scratchを6 cell追加し、load結果はpage headerで直接分解。全256値・再帰・BF/CIR・出力形式を照合。RLE op数を減らす選択肢で、全ONの時間改善は前提にしない。 |
| interpreterの非同期比較idiomの一括化 | 採用 | 全256×256入力で出力・raw/RLE命令数を照合。実行時の補助セルと境界を検査し、不成立時は通常実行。full28と同じcompiler BFの短いwide-globalコンパイルでsample実行時間9.28%減。 |
| clear loopの命令数を逆元で計算 | 採用 | 全256入力×128奇数増分で従来の反復数と一致。比較一括化との合計で短いwide-globalコンパイルを12.28%短縮（profileなし）。full自己入力は再測定していない。 |
| interpreterの進捗処理分離とsite遅延取得 | 採用 | 進捗有無・countdown判定をinline化し、時計・通知処理をcold関数へ分離。非profile実行ではpoll時だけsiteを取得し、16,384回のpoll間隔・中断snapshot・raw/RLE/native counterを維持。通常release・圧縮BFの各3組の試作比較で全ON・2,788-byte入力のexecute中央値6.403→4.316秒、RLE-only・583-byte入力20.366→15.410秒。本体でも通常BF/圧縮BF・RLE-only/全ONの出力と全counter一致、workspace 375テストpass。[perf測定と取り込み記録](optimize_logs/INTERPRETER_PERF_RESULTS.md)。stage3全体の時間は未測定。 |
| interpreterのcounter配置変更とBF decoder inline化 | 採用 | privateなMachineのraw/RLE counterをoptimization statsで離し、Runs::next/run_atをinline化。配置の理由はコードコメントに保存。通常release・各3組の併用比較で圧縮BFのRLE-only execute中央値15.846→11.243秒、全ON・2,788-byte入力4.627→4.061秒、通常BFのparse 4.167→2.106秒。本体でも通常BF/圧縮BF・RLE-only/全ONの5実行で出力と全counter一致、workspace 375テストpass。CPU/LLVM依存の改善で、stage3全体は未測定。[測定と取り込み記録](optimize_logs/INTERPRETER_NEXT_OPTIMIZATIONS.md)。 |
| interpreterの通常BF一括parse・RLE-only専用実行・Move countの距離利用 | 採用 | 通常BFの連続同一命令を一括読みし、物理offsetとprofile分割を維持。非profile・RLE-onlyでは24-byte payloadとjump先で再帰call・命令の二重参照を省き、局所counterをpoll前と終了時に保存。実行ループのinlineを抑制。通常経路のMoveも同方向の距離からraw countを求める。通常release・各3組の併用比較で通常BF/RLE-onlyのexecute中央値11.686→7.674秒、parse 2.105→0.213秒、全ON・2,788-byte入力4.209→4.011秒。BF出力・全counter一致、workspace 381テストpass・clippy成功。生成BFは不変、追加実行IRで圧縮RLE-onlyのpeak RSS 96.6→162.4MiB。stage3全体は未測定。[測定・取り込み記録](optimize_logs/INTERPRETER_RLE_EXECUTION_AND_PARSER.md)。 |
| emit_move_toの同一位置での早期return | 試作のみ・不採用 | 4入力で出力一致したがnative operationsが0.85〜1.09%増加。追加の等値比較・制御の費用が上回った。 |
| emit_hex_byteのwhile化 | 試作のみ・保留 | 4入力で出力一致、native operations削減は0.024〜0.182%。速度改善は確認できずproductionに残していない。emit_repeat_characterの既存whileは維持。 |
| 空Goto threading・到達不能除去・ID compaction | 採用 | source/CIRで出力一致、helloのprocess wall短縮。主効果はdispatcher往復削減。full selfhost改善は未確認。 |
| continuation除去のみでIDを詰めない案 | 不採用 | 疎なpageがequality scanを選び、生成BFが増大した。密なID配置を維持する。 |
| arena_advanceの桁上がり付き加算 | 不採用・試作撤回 | 境界とselfhost検証は通過したが、helloのraw/RLE換算命令とprocess wallが悪化。native operation削減だけでは採用しない。 |
| 同一関数の非空Branch後継inline化（2c） | 再評価後に採用 | 当初の少数wall測定による不採用をpaired比較で見直した。source/CIR複数ケースでBF execute短縮を確認。生成BF増加を伴う。全入力で差を識別できたわけではなく、end-to-end/full selfhost改善は未確認。 |
| 局所CFG構造化（2d） | 採用 | source/CIRの複数入力でBF execute短縮と出力一致を確認。call・portal等の境界を維持し、通常loweringで有効化。frame guard追加とID配置変化を伴うため、削減全体をloop化だけの効果とは解釈しない。full selfhost時間の改善は未確認。 |
| selfhostのlocal if/while保持 | 採用 | BF出力でdispatcher往復を省略し、call・return・portal・239-cell上限は従来経路へ戻す。試作の通常BF・583-byte入力でexecute中央値はRLE-only 29.24→19.01秒、全ON 4.95→1.24秒、compiler BFは約0.09%増。compressed＋全ONのstage2＋stage3は20分49→20分38秒（各1回で改善断定不可）。公開CIR v2でもLoopへ変換し、旧v1は読込可能。通常BF・RLE-onlyの全段時間は未測定。 |
| selfhostの構築時Goto省略 | 採用（Goto単独） | ifの生きた終端・空の終端とwhileの空入口を再利用し、tailを復元して後続命令を追加。全CIR走査・命令複製なし。BF/公開CIRでreturn・空の枝・入れ子・loop入口を検証。固定compiler入力のcontinuationは5,948→5,792、empty Gotoは219→63、命令数23,420は不変。通常BF・583-byte入力のexecute中央値（各3回）はRLE-only 18.806→18.668秒、全ON 1.226→1.179秒、動的RLE−0.64%、compiler BF＋0.020%。追加実装の自己コンパイル費用を踏まえ、semantic定数畳み込みと定数条件除去は外した。[Goto単独の取り込み記録](optimize_logs/SELFHOST_GOTO_ONLY_ADOPTION.md)。Goto単独の全段時間は未測定。 |
| IR継続・遷移・終端・phase・portal集計 | 採用 | 出力・通常counter一致とaccounting、source/CIR測定を確認。計測費用があるためオプトイン。BF hidden dispatch/navigation費用は測れていない。 |
| BFCRLE v1テキスト圧縮 | 採用（オプトイン） | Rust版出力のSSD書込量を削減。通常BF互換を維持し、profileの展開後ordinal/identityとinline markerを保つ。セルフホスト版にもcompressedエントリを追加し、通常mainとbinary CIRを維持。 |
| interpreter RemoteTransfer | 採用 | BFの意味から経路不変性を実行時検証してScan往復を一括転送へ置換。source由来BFの複数入力で出力・論理counter一致とexecute短縮を確認。不成立時は通常実行。CIR/full selfhost時間比較は未実施。 |
| frame/global byte搬送のunary既定化 | 採用 | RemoteTransfer有効時のコンパクトケースでexecute短縮を確認。nibbleはBF命令数を抑える選択肢として`--enable-nibble-transfer`に保持。offset/window移動・ABI配置は維持。full selfhost速度は未測定。 |
| stage2 BF最適化器のcount読み書き削減 | 撤回（最適化器ごと撤去） | token kindに応じたlaneだけを読み書きし、相殺時の書き戻しを除去。最適化規則と生成出力は維持。小入力のbyte単位portal要求削減とIR/BF照合を確認。 |
| HIRの局所Frame lowering | 採用 | 単純なローカルwhileの非ゼロ条件・Output・定数更新を直接Frame命令にし、割当て前に不要な一時セルと条件の0/1化を除く。emit_repeat_256の反復は通常BFの最小形となり出力ベンチを短縮。複雑な制御は従来経路、多箇所inlineは未拡張。 |
| Frame Compareと非同期分岐による比較 | 採用 | source/binary CIRの比較をABI loweringまで保持し、反復内のoperand複製を省く。全8-bit入力・両ABI配置を検証。比較ベンチの時間短縮を確認したが、付随する既存inline/CFG簡約も含む。一部生成BFサイズは増加。full selfhost時間は未測定。 |
| 連続copyのrestore共有とzero destination | 採用 | aggregate、aggregate引数/戻り値、portalの連続copyではrestoreを列の先頭で一度だけclearする。新規callee frameの引数領域と、直前にclearしたportal protocol fieldではdestination clearも省く。32-cell引数/戻り値fixtureでnative 20.2%、RLE 21.7%、raw executed 23.0%減、出力一致。full selfhost全体の速度向上率は未測定。 |
| dead sourceのCopyを破壊的Transferへ変換 | 不採用・撤回 | 後続で読み取りなしに上書きされる局所Copyだけを変換。compiler artifactは983 bytes減ったが、代表compiler実行の統計は不変だった。 |
| boolean Compareのzero scratch再利用 | 採用 | countdown後にzeroの`E`をfalse値のmaterializeへ再利用し、`false=0`ではless側のsetも省く。全8-bit入力・ABI配置と代表selfhost入力の出力一致を確認。artifact 1,144 bytes減、代表native削減は0.028–0.033%で、比較コスト全体を解消するものではない。 |
| wide serializerの補数側比較 | 採用 | `K>128`の`x<K; x-=K`をwrap後の小さい補数比較へ変形。0〜999のserializer fixtureで出力一致、native 10.70%、RLE 12.81%、raw 5.04%減。代表stage2例の統計差はなく、wide経路限定の改善。 |
| global copy内のdecimal digit再利用 | 保留 | 距離桁を6往復で共有する候補。出力一致、wide-global合成例でnative 0.76%減だが、代表例は±0.04%程度でartifact約37KB増。 |
| transfer内部の既知位置展開 | 不採用・撤回 | source/destination往復の`emit_move_to`を直接展開。stage8出力は一致したが、native 0.88%、RLE 1.07%、execute 5.3%悪化。 |
| portal windowのstage-aware zero lane | 採用 | D=16の往路・復路で消費済みnibble counterを後続stageのzero laneへ追加。異なる値を持つ4096セル相当のglobal配列を複数chunk・長距離offsetで検証して出力一致。global-largeではBF 185,487→184,673 bytes、同一入力の1 requestあたりnative 16.2%、RLE 11.9%減。load/storeのpayload laneは不変条件が不足するため追加していない。 |
| global copyのstatic-side restore scratch | 不採用・撤回 | global→frame scalar copyのrestoreだけをD=16 static scratchへ移した。出力は一致したが、global-triple BF 35,330→36,674 bytes、global-large 184,673→221,538 bytesとなり、static navigationが増加分を上回った。 |
| portal nibbleの固定距離dispatch | 不採用・撤回 | nibble値ごとのlocal equality dispatchで、値ごとに一回の`value*stride`交換を試した。長い異値配列の出力は一致したが、heterogeneous fixtureのBF 21,613→83,003 bytes、global-large 184,673→307,453 bytes。4-bit popcount分解はこの比較表を使わない別実装が必要で、productionには残していない。 |
| phase/portal計測のレビュー修正 | 採用 | 設定入力上書きを拒否し、portalなしの別phaseを挟む隣接も切断。実入力・options identityを照合し、未知CIRへ固定ID mappingを流用しない。 |
| 高い再訪率を根拠にportal batchを優先する判断 | 撤回 | 開始chunk再訪はphase全体の履歴指標。直前要求の近さやcall/I/O/aliasを跨ぐbatch安全性を示さない。候補を調べる根拠までに限定する。 |
| selfhost初期化ありlocal宣言の先行clear省略 | 採用（既定ON、公開CIR共通） | initializerが全域上書きする場合のみ省略し、未初期化宣言はzero維持。固定arena RLE−0.0153%、shadowing／文字列／loop再利用／short-circuit副作用を検証。[評価](optimize_logs/SELFHOST_DEADLINE_LOOP_20261010.md)。 |
| selfhost arena_advanceのin-place slot更新 | 採用（既定ON） | 中継localと最終copyを除去、比較・carry規則は維持。compilerのarena入力生成RLE単独−7.038%、新helper入力の実行−7.337%。全65,536 pair・bank境界・overflow・caller保存／公開CIR確認。旧carry試作とは別変更。[評価](optimize_logs/SELFHOST_DEADLINE_LOOP_20261010.md)。 |

sourceのphase別IR集計では`arena_advance`が熱い関数として確認され、局所構造化の候補に残る。
CIRの関数名は推測しない。frame/global regionと再帰activationを区別し、
同phaseラベルの再帰はphase境界として扱わない。

## 未検証の案

頻度に基づくPC配置、portal連続処理・専用lane、PC多分割は未採用。
局所構造化は単一入口の直列・分岐合流・then側back-edgeを扱う。
else側back-edge、複雑な非構造CFG、call/portal/abortを含む外側while全体の構造化は未対応。
BF hidden dispatch/navigation計測とfull selfhost時間比較も未完。
後続実験は`SELFHOST_OPTIMIZATION_EXPERIMENTS.md`を参照する。

## このコミットの作業結果

### 大小比較をFrame Compareとして保持

sourceのHIR loweringとbinary CIR adapterで、大小比較の意味を保持する
`FrameInstruction::Compare`を生成する。入力2値のsnapshotをunsigned比較し、
両operandを0にしてから指定した結果値をdstへ書く。operand/dstのaliasを許す。
CIR VM、validation、slot allocationのread/write集合とremappingを対応させた。

BF backendは既存ABI Scratch0..3の4連続セルを使う。比較反復の非ゼロ判定を、
入口と出口のpointer位置が異なる非同期分岐で実装し、各反復のoperand複製・復元を除く。
作業セルは出口ですべて0、context originへ復帰。D=8/D=16の両配置を扱う。
通常BFの意味だけを使用し、interpreterやBFCRLE形式は変更しない。
binary CIRでは逆向き比較のswapと、結果を反転する追加boolean化も省く。

Tape IR、汎用非破壊Branch、十進変換の定数特殊化、多箇所inlineは追加していない。
BF/mapは再生成が必要。IR artifact identityをv4へ更新し、phase設定も再生成する。

### 検証と測定

- `comparison_lowering.rs`: sourceの全256×256組の4種大小比較、元値保存、
  local CFG構造化ON/OFF、D=8/D=16でIR/BF結果を確認。
- binary CIRも全256×256組・4比較・D=8/D=16を確認。
- public Compareのframe/global/AbiValue間alias、任意の真偽結果値、
  operandのclearとdst書込み順を確認。
- `cargo test --release --workspace`成功（286件）。
  ログ: `tmp/compare-tests-final.log`。
- `scripts/verify-stage2-selfhost.sh`成功。
  ログ: `tmp/compare-stage2.log`。
- `scripts/verify-selfhost-compressed.py`成功。全18例の展開後命令列一致と、
  反復数・十進境界のIR/BF結果一致を確認。
  ログ: `tmp/compare-compressed-verification.log`。
- 比較ベンチ: `scripts/comparison-lowering/run.py`。
  変更前9884870のbinaryとcandidateを同じinterpreterでAB/BA交互5組測定。
  全ペアの4比較とoperand出力を含む。時間はstats有効のprocess wall（execute専用ではない）。

| 比較ベンチ | 変更前 | 変更後 |
|---|---:|---:|
| process wall中央値 | 2.579 s | 0.962 s |
| native operations | 567,770,227 | 284,373,322 |
| raw BF命令換算 | 55,662,509,210 | 12,779,247,956 |
| RLE命令換算 | 32,086,307,245 | 1,864,472,662 |
| 通常BF source bytes | 5,970 | 18,321 |
| max pointer | 93 | 59 |

出力393,216 bytesは期待値と一致。ログ: `tmp/compare-pairs-bench.log`。
比較loweringによるframe縮小で既存の単一使用void inlineが成立し、
このfixtureは2関数7continuationから1関数1continuationにも変化する。
したがって約2.68倍の速度は比較template単体の効果ではない。
同時にsource bytesは約3.07倍へ増えるため、サイズが必ず縮むとは主張しない。

full9と同じセルフホストsourceから実行用BFを生成し、
hello / stage8_aggregates入力を同じinterpreterでAB/BA交互4組比較した。
生成結果は両variantでbyte一致した。process wall中央値はhello 0.839→0.730 s、
aggregates 1.598→1.573 s。特に後者は小差であり強い速度改善の根拠にはしない。
実行用compressed BFは6,295,086→6,289,632 bytes。
ログ: `tmp/compare-bench.log`。比較以外の配置・continuation変化も含む。

full selfhostを再完走しての速度測定は未実施。
セルフホストBFC側のBF生成アルゴリズムは変えていないため、
full9の出力命令列が5.5 TB相当になる問題を解決した変更ではない。

次のコミットではこの作業結果節を置き換え、採否・理由・制約を保持する。

## Portal詳細profile・コンパクト再現（2026-09-15）

**診断基盤を採用。ABI、nibble搬送、RemoteTransferの実装は変更していない。**
現状のproductionコードから短時間の再現を作れることと、搬送前の分解・要素選択・window交換を
別々に観測できることを確認した。profile付き生成BFは変更前のRust compilerとbyte単位で一致した。

### 測定条件

`tmp/portal-profile-evaluation`に12ケースの結果、`tmp/portal-profile-values`に搬送値を変えた
6ケースの結果を保存した。各directoryの`manifest.json`、`runner.py`、source/input、BF/map、
raw profile、`summary.json`と`report.md`が再現情報である。
通常測定はprofileなし、1回warmup後5組のON/OFF交互実行の中央値。前者は遅い設定で約2秒、
後者は約0.5秒を目安に校正した。各processは60秒timeout。
Rust/interpreterはrelease build、D=16、unlimited tape、同一BF・入力を使用。
sample/countersは別実行。compile・parse・RSSと全runの値も記録した。
長時間のcompiler自己入力は実行していない。

### 得られた内訳

| ケース | 圧縮BF bytes | RemoteTransfer ONの主なexclusive sample |
| --- | ---: | --- |
| 7byte要求搬送、padding 16セル | 1,263 | bit分解93.4%、搬送3.0% |
| 7byte要求搬送、padding 256セル | 1,368 | bit分解92.7%、搬送3.1% |
| 16要素×3セルのglobal配列 | 35,330 | 分解23.3%、要素選択20.2%、window交換15.0% |
| 16要素×3セルのframe配列 | 30,676 | 要素選択32.3%、window交換20.8%、offset12.3% |
| 大きいglobal配列・chunk境界 | 183,678 | window交換43.4%、分解23.3%、offset10.4% |
| production optimizerの抜粋 | 99,517 | dispatch38.5%、分解17.6%、要素選択9.6%、window交換4.7% |

共有祖先へ融合した命令の費用は親へ残した。表はsubsetであり、残余を子へ推測配賦していない。
また、異なるケースのsample割合は分母が違うため、速度比として比較しない。

7byteの搬送fixtureでは各要求がnibble 6本＋unary 4本の計10回のRemoteTransferとなり、
全256値・両paddingでnative site帰属をテストした。測定した全ケースでfallbackは0だった。
これは「RemoteTransferになっていないため遅い」という説明を支持しない。
分解loopは転送とは別に残り、準備が主な費用になる条件を約1.3KBのBFで再現できた。

要求byteを7本とも同じ値にした場合の、profileなしのwhole-fixture平均は次のとおり。
初期化・観測・後処理も含むため、routerだけのlatencyではない。

| byte値 | ON ns/要求 | OFF ns/要求 |
| --- | ---: | ---: |
| 0 | 639 | 613 |
| 1 | 1,154 | 933 |
| 15 | 2,995 | 5,742 |
| 16 | 3,369 | 4,916 |
| 127 | 19,350 | 34,887 |
| 255 | 37,715 | 69,707 |

大きい値ではRemoteTransferの改善後も分解費用が残る。小さい値ではprobeの固定費用もあり、
必ずONが速いとは限らない。この表は当該runの中央値であり、実際の要求値分布を代替しない。

### 判断と限界

- この時点では次の独立実験としてrouterのbit分解を省く搬送のA/Bを優先した。
  単純転送のnative化との優劣はこの測定だけでは確定せず、2026-09-16の独立比較で判断した。
- 小配列では16通りの要素選択も費用が大きい。小配列専用の選択やaggregate一括転送を
  次の候補として維持する。大配列ではwindow交換の比重が高く、別の条件で評価する。
- frame配列にはglobal routerがない。stackに置いても同じ費用になる、という説明は不正確。
  一方で要素選択・window交換は残るため、関数の固定領域化だけで配列の費用が消えるわけでもない。
- optimizerの抜粋はfull14とdispatch規模・PC値・call stack・仕事の割合が異なる。
  primitive fixtureの制御値はPCとしてdispatchされない。full14と同じ比率や改善率は主張しない。
- 全source fixtureをIR出力と照合し、配列のIR load/store数、全初期化payloadとcaller sentinelの保存を確認。
  ON/OFFの出力・logical BF/RLE count・max pointerも一致した。
- `cargo test --workspace`、全targetのClippy、profile追加前とのBF一致が通過した。

## Byte搬送をunary既定へ変更（2026-09-16）

**採用。Rust backendのnibble搬送を`--enable-nibble-transfer`で選択する方式にした。**
global scalarからframeへのcopy、およびglobal routerのoffset/accessor/resume low byteが対象。
source/CIR、通常BF/圧縮BF、profile付き出力で共通に指定する。
offset分解、base-16 window移動、frame/static配置とscratch予約は維持した。
stage2のBFC製backendは変更していない。

### full15の観測と判断

以下は変更前のfull15を読んだ時点の記録。後の実験で`full15.metrics`が上書きされたため、
現在の同名ファイルとは一致しない。独立A/Bのartifactは別directoryに保存している。

`full15.metrics`の210〜220分の差分では、routerの複数のnibble/unary siteが
それぞれ約2.7〜3.0万sample増え、global navigationも約1.7万増えている。
序盤のdecompose/exchangeだけを改善して終わる説明では不十分である。
ただし保存されているのは累積top10表示で、最終profile JSONはない。
ここから全siteの割合やnibble有無の実行時間差を確定してはいけない。

RemoteTransferはunary loopも一括実行できる。一方、nibble化は分解処理を追加し、
対象byteの転送を二つのloopに分ける。global要求7byteでは計10本から7本へ減らせる。
各loopに経路探索が必要なため、分解だけでなく長いstackでの搬送も比較した。
RemoteTransferのない実行では値による往復回数の削減が有利になる条件が残る。

### 独立したA/B測定

次のコマンドで測定した。

```sh
python3 scripts/portal-profile/compare-transfer.py tmp/nibble-transfer-evaluation \
  --baseline-compiler tmp/nibble-transfer-baseline/bfc
```

release build、unlimited tape、profileなし、warmup後5組のAB/BA交互実行。
RemoteTransfer ON/OFFを別々に校正し、それぞれの遅いvariantを約1秒にする。
同じ組の入力・反復数は同一。表は実行時間の中央値を入力record数で割った値であり、
初期化・観測・後処理も含む。長いstackは有効なframeに4,064個のlive caller chunkを追加したfixture。

| ケース | ON: nibble ns/record | ON: unary ns/record | ON時間変化 | OFF時間変化 |
| --- | ---: | ---: | ---: | ---: |
| global scalar snapshot | 13,744 | 874 | -93.6% | +16.7% |
| production optimizer抜粋 | 14,307,067 | 10,839,705 | -24.2% | -8.7% |
| global 16要素×3セル | 45,419 | 31,799 | -30.0% | -8.4% |
| 同配列・再帰8段 | 49,100 | 35,412 | -27.9% | -3.2% |
| 大きいglobal配列・chunk境界 | 42,125 | 30,885 | -26.7% | -9.1% |
| 搬送単体・padding 16 | 20,453 | 987 | -95.2% | -20.1% |
| 搬送単体・長いlive stack | 77,129 | 47,762 | -38.1% | +52.1% |

変化はnibbleを基準とし、負がunaryの短縮。全7ケースのONでpaired差のbootstrap 95%区間も
負になった。全source fixtureのnibble有効BFは変更前7367a75のcompilerとbyte単位で一致した。
通常のportal単体は1要求7本/10本のRemoteTransferとなることを全256値で検証。
長いfixtureは両方式ともrunあたり1回のfallbackを含み、それも時間・counterへ含めた。
生成BFサイズはoptimizerが99,517→94,952 bytes、小さい搬送単体が1,263→436 bytes。

### 検証と制約

- `cargo test --workspace`、`cargo clippy --workspace --all-targets -- -D warnings`が通過。
- source/CIRのglobal snapshot・動的配列アクセスを両方式・両RemoteTransfer設定で照合。
  通常/圧縮BF、profile/embedded mapのBF identity一致と、flagで生成BFが変わることを検証。
- 搬送単体の全256値、短い/長めのframe、native site帰属を両方式で検証。
- 測定は毎runの出力をIRまたは制御byte列と照合した。同じBFのRemoteTransfer ON/OFFで
  pilotのlogical BF/RLE命令数と最大pointerも一致した。
- `tmp/nibble-transfer-evaluation`に全pair、BF/map、入力/期待値、binary/source hash、script snapshot、
  bootstrap区間を保存。sample/countersの別診断は`tmp/nibble-transfer-diagnostics-unary`と
  `tmp/nibble-transfer-diagnostics-nibble`に保存した。診断の短い測定時間は速度判断に使わない。
- RemoteTransferがなくても、小さい値・短い距離では分解費用が勝つ場合があるため、
  「なしならnibbleが常に速い」とはしない。BF命令数とnative実行時間も区別する。
- full15のphase分布とfull selfhost改善率は未検証。長時間のcompiler自己入力は実行していない。
  navigationやwindow交換自体は残り、portal往復削減・専用laneは引き続き別の課題である。

## stage2 BF最適化器の不要なcountアクセス削減（2026-09-16、撤去前の測定）

`09_bf_optimizer.bfc`で、合併する分岐に入ってから必要なcountを読むよう変更した。
加算・奇偶判定はlow byteだけ、pointer移動は3byte、括弧等はcountを使わない。
書込みも同じkind契約に限定し、相殺されたtokenと変化しないkindへの書き戻しを省く。
最適化規則、16 tokenの容量、生成BFの形式は維持する。slotの未使用laneには古い値が残りうる。

`tmp/portal-next-review`に変更前/後のoptimizer抜粋sourceと生成BF、入力・出力、IR metricsを保存した。
production fixtureの4 blockで、実行されたIR load/storeのcellsを合計すると、
byte単位portal要求はload 2,008→1,020、store 1,324→764、合計3,332→1,784（46.5%減）。
この入力の最適化済み出力184 bytesは一致した。
80 blockを同じRemoteTransfer有効のinterpreterで、profileなし・warmup後5組AB/BA比較した参考値は、
execute中央値840→688 ms（約18%短縮）。全runの出力一致を確認した。
ログは`io-benchmark.*.log`、全測定値は`io-benchmark.json`、source/BF/binary/input hashは`io-manifest.json`。
長時間のcompiler自己入力やfull phaseの速度比較は実行していない。

`verify-stage2-bf-optimizer.py`は580ケースのIR/BF・通常/圧縮の照合と50プログラムの意味比較が通過。
全count laneを使った後にring slotを再利用する3ケースも、期待する命令列と照合する。
logは`tmp/portal-next-review/verification.log`。
二段portal配置・小配列accessor・interpreterの変更は本変更に含めない。

## 素朴なBFCRLE出力への復帰（2026-09-16）

full16について、ユーザーから生成コードの削減量に対してコンパイル時の負担が大きいとの報告。
移動run圧縮換算で約300→225 MiBという削減と、約26 MBの出力進行を根拠に、
最適化導入前の即時出力へ戻す。完走時間が約10倍という予想は実測で確認した値ではない。
kind/count配列とflush/resetを撤去し、反復回数の可逆な圧縮のみを行う。
整数幅の修正・診断・Rust側の最適化は維持する。full selfhostの再実行は行わない。
`portal-profile`の`optimizer`というcase名は既存コマンドとの互換用に残すが、
現在は即時serializerを実行するため、旧測定とは処理内容・出力が異なる。

検証結果:
- `verify-selfhost-compressed.py`: 全サンプルの通常/圧縮命令列一致、全byte反復数・24-bit境界のIR/BF一致。
- `verify-stage2-selfhost.sh`: 小入力のコンパイル・生成BF実行を含むstage2回帰検証成功。
- `verify-stage2-limits.py`: 301関数、255/256境界、frame上限、overflow拒否、16-bit offset加算の検証成功。
- `portal-profile`の出力fixture: 4 blockのIR/BF出力一致（420 bytes）。
- serializer本体は`0400bc4`の実装との一致を確認。helloは通常848 bytes、圧縮276 bytes。
ログは`tmp/simple-output-{compressed,stage2,limits}.log`。

## full28後のinterpreter比較・clear最適化（2026-09-21）

### 結果と測定範囲

**interpreterの2変更を採用。短いwide-globalコンパイルでexecuteを12.28%削減した。**
full28の自己入力による約48分の実行は、ユーザーの追加指示に従い再実行していない。
したがってfull全体が10%以上速くなったという実測結果ではない。
`metrics.sh`は評価設定の参照に使い、同じcompiler BFに短い入力を与えて比較した。

baselineは`abe7863`から別directoryへ取り出してrelease buildしたinterpreter。
candidateも同じtoolchainのrelease build。compiler BFは両者とも
`logs/full-selfhost-20260921-025357/tmp.bf`で、FNV-1aは`1441e285160166f4`、
展開後命令数は5,602,933,113。BFCソース、Rust compilerの生成物、ABIは共通である。
各入力をAB/BA交互4組、他のbenchmarkと重ねずに測定し、内部execute時間の中央値を比較した。
下表はprofileなし・stats有効・unlimited tape・progress無効。独立したwarmupは設けていない。

| コンパイル入力 | baseline execute | candidate execute | 削減 | process全体 baseline → candidate |
|---|---:|---:|---:|---:|
| hello | 0.044437 s | 0.041698 s | 6.16% | 0.645271 → 0.587052 s |
| stage7_globals | 0.566581 s | 0.522368 s | 7.80% | 1.100812 → 1.034080 s |
| stage8_aggregates | 0.509171 s | 0.475530 s | 6.61% | 1.068841 → 0.973956 s |
| wide-globals | 7.054007 s | 6.187741 s | 12.28% | 7.555080 → 6.705397 s |

wide-globalsは16個の`cell[255][256]`配列に、各8組の定数indexによるstore/load/outputを行う
7,256-byteの合成ソース。full28で熱いwide距離のBFシリアライズを短く再現する。
実際のcompiler自己入力とはphase・値・関数の頻度分布が異なる。
短い3例ではparseの約0.4〜0.5秒がprocess時間の大部分を占めるため、
process時間の差をそのまま長時間selfhostへ外挿しない。

全32 runで出力byte列、raw BF命令数、RLE命令数、最大pointerが一致した。
wide-globalsのnative operationsは1,775,302,461 → 1,558,333,357（12.22%減）。
clearの改善はnative operationの内部処理を減らすため、native数には現れない。
全run・入力・出力・binary/BF SHA-256は`tmp/full29-compare/combined/`に保存した。

`metrics.sh`と同じfull28 map・sample mode（1 ms）でもwide-globalsを別途4組交互測定した。
execute中央値は**8.284547 → 7.253367秒（12.45%減）**。
各pairの削減率は10.54%、12.85%、13.40%、9.72%で、常に10%以上という意味ではない。
process全体は13.675600 → 12.667579秒。約30 MBのprofile JSON生成等の固定費用がある。
短時間評価のためprogressは無効にした。ログは`tmp/full29-compare/combined-profile/`。

比較一括化だけの独立評価では、同じfull28 profile mapを使うsample modeで
hello 2.45%、stage7 3.50%、stage8 2.66%、wide-globals 9.28%のexecute削減だった。
最後の中央値は8.326135 → 7.553816秒。
ログは`tmp/full29-compare/bench.jsonl`、`tmp/full29-compare/wide/`。
このsample測定と上表のprofileなし測定の差を、clear単独の効果として差し引かない。

### 採用した実装

1. `compare_loop.rs`でBF idiom
   `[>>+<[-<->>-]>[-<<[-]>>>]<<<]`を認識する。
   入口の4セルが`L,R,0,0`なら、出口は`0,max(R-L,0),0,0`、pointerは入口と同じ。
   左右を同時に減らす回数と残余clear回数から、raw/RLE命令数・loop回数・移動量も正確に計算する。
   補助セルが非ゼロ、または必要なセルが未確保なら、テープを変更せず通常実行へ戻す。
   絶対アドレス・ABI field・profileのstable keyによる認識は行わない。
   通常BFとBFCRLE1/2を扱い、複数profile rangeにまたがるものは融合しない。
2. clear loopで残っていた`iterations_to_zero`のRust反復を除く。
   奇数増分`d`のloop回数は`initial * (-inverse(d)) mod 256`。
   読み込み時に逆元を計算しておき、実行時はwrapping乗算1回で求める。
   `[-]`、`[+]`だけでなく、認識対象だった全128種類の奇数増分を扱う。
   zeroへの書込み自体は以前から一括化されていたが、診断用の正確な計数には反復が残っていた。

これらは現interpreter上での改善である。生成するBF命令列は変わらず、
他のBF interpreterでも同じ速度向上が得られるという意味ではない。
差分も返す比較の別templateは、今回の比較idiom認識には含めていない。

### 探索した案と判断

| 層・案 | 確認したこと | 判断 |
|---|---|---|
| BFC: emit_repeat_character | 既存whileが固定展開より速いというユーザーの実測と過去の記録を確認 | whileを維持 |
| BFC: emit_hex_byteの4段比較をwhileへ変更 | 4入力の生成出力はbyte一致。native削減は0.024〜0.182%、単回のexecuteに改善なし | 試作を`tmp`に保持、productionは変更しない |
| BFC: emit_move_toで現在位置と同じならreturn | global書き戻しを省けるが、4入力のnative数は0.85〜1.09%増加。出力は一致 | 不採用。追加比較・制御の負担を避ける |
| Rust backend: 定数比較・比較template変更 | full28の比較は約20.3%。現templateを汎用BFとして一括実行できる。過去のCompareConst試作はnative削減がほぼなかった | 今回はinterpreter側を採用。生成BF削減とは分ける |
| ABI: scalar globalの配置変更 | `StaticLayout`の実装は既にaggregateの後、anchor近傍へscalarとremote-copy scratchを配置している。ABI文書冒頭の概略図の順序だけから「巨大配列の向こうにscalarがある」と判断できない | 単なるscalar並べ替えでは動的stackのscan往復を解消できない |
| ABI: D変更、専用lane、portal batch | D=16のoffset分解・window交換・frame予約と結び付いている。近接要求や同じchunkへの再訪だけでは、call・alias・再帰を跨ぐまとめ処理の安全性を示さない | 今回は保留。原理的に不可能とは結論しない |
| dispatcherのさらなる一括化 | 現在もcountdown chainを認識するが、case後のtailではpointerとguardが動的に変わりうる | tailを単に削除することはできない。runtime guard付きの省略は将来候補 |
| navigationの結果cache | stackのpush/popや任意値を持つauxの更新でscan経路が変わる | 固定アドレスだけのcacheは不正。書込みによる無効化か経路検証が必要 |

BFCの2試作は`tmp/full29-compare/{hex-while,move-equal}.{bfc,bf}`、
観測は`tmp/full29-compare/bfc-bench.jsonl`。単回時間は採用根拠にせず、
追加実装に見合うnative削減がなかったことと、出力が一致したことを記録する。
残るABI案には別の安全性検証・代表負荷での評価が必要であり、今回一括導入しない。

### 検証と再現

- `cargo test --release --workspace`: 296件成功、既存のignore 1件。
  比較の全65,536入力、clearの全32,768入力/増分、テープ端・unbounded growth・
  不正な補助セルからのfallback・near miss・profile境界・各profile modeと計数一致を含む。
- `cargo clippy --release --workspace --all-targets -- -D warnings`: 成功。
- 比較一括化を入れた段階の`verify-stage2-selfhost.sh`: 成功。
  最終版のclear変更も全workspaceテストと全奇数増分照合で確認した。
- 最終版の`verify-selfhost-compressed.py`: 全18例の展開後命令列、全byte反復数・
  24-bit境界のIR/BF出力が一致。
- ログ: `tmp/full29-compare/{final-workspace-tests,final-clippy,selfhost-tests,final-compressed-tests}.log`。

短い同条件の再測定コマンド（`--out`には未使用directoryを指定する）:

```sh
python3 scripts/compare-loop/run.py \
  --baseline tmp/full29-compare/bf-interpreter-baseline \
  --candidate target/release/bf-interpreter \
  --program logs/full-selfhost-20260921-025357/tmp.bf \
  --profile-map logs/full-selfhost-20260921-025357/tmp.bfmap.json \
  --case wide-globals --pairs 4 --out tmp/compare-loop-recheck
```

`--profile-map`を省くとprofileなし、`--case`を省くと上表の4入力を測定する。
各processは60秒でtimeoutし、compiler自己入力は生成しない。
runごとに出力と論理counterを照合し、fixture、manifest、時間、SHA-256を保存する。

## 比較idiom自体を短縮する追試（2026-09-21）

ユーザーの指摘を受け、`BF_OPTIMIZATION_NOTES.md`の「破壊的な大小比較と差分の同時計算」に
リンクされた[記事](https://zenn.dev/angel_p_57/articles/2d6f2f36eb235a)の短いcoreを試し、採用した。
前節では、このcompiler側の置換を比較せずinterpreterの認識を先に追加していた。

旧Compareのcoreは`[>>+<[-<->>-]>[-<<[-]>>>]<<<]`。
新形はscratchを`右operand,flag=1,zero=0,左operand`とし、coreを`[>>>[-<]<<-]`へ変更した。
両counterが非ゼロの1反復はraw 18→11、RLE 14→8命令となる。
新形は大小によって出口pointerが異なるため、その後の合流、boolean化、任意のtrue/false値、
差分の符号、scratch全消去まで実装している。core単体の時間比較ではない。
左右を入れ替えて「右>左」でstrict lessを求めることで、等値を区別する追加判定を省いた。
差分は従来と同じwrappingの「左−右」、全operand/output aliasの契約を維持する。

まず両者を同じ比較認識追加前のinterpreter
`tmp/full29-compare/bf-interpreter-baseline`で実行した。
RLE・clear・transfer等の既存最適化は有効だが、旧形・新形ともcompare専用認識はない。
profileなし・stats有効・unlimited tape・progressなし、AB/BA交互4組のexecute中央値:

| 入力 | 旧template | 新template | 短縮率 |
|---|---:|---:|---:|
| 全256×256 pairの4比較とoperand出力 | 0.932838 s | 0.557576 s | 40.23% |
| stage7_globalsのコンパイル | 0.609192 s | 0.601861 s | 1.20% |
| stage8_aggregatesのコンパイル | 0.541557 s | 0.529636 s | 2.20% |
| wide-globalsのコンパイル | 7.349030 s | 6.989854 s | 4.89% |

全32 runで出力byte列は一致。比較前後の移動・合流も変わるため、coreの短縮率を
プログラム全体のraw命令数や時間へ適用しない。生成compiler BFは6,026,016→6,024,932 bytes。

interpreterも新しいcoreを一括化できるようにし、旧形の認識も既存artifact用に保持した。
新形はflag=1とzero=0、必要セルの確保を実行時検査し、不成立時は通常BF実行に戻す。
入口counterがzeroなら補助セルを参照しない。終了pointerと残余もそのまま保持し、
raw/RLE命令数・loop回数・移動量を正確に集計する。ABIアドレスやprofile keyには依存しない。

旧compiler＋旧形認識VM（今回の開始時点）と、新compiler＋両形認識VMも別途4組で比較した:

| 入力 | 変更前 | 変更後 | 観測 |
|---|---:|---:|---|
| 全pair・4比較 | 0.048015 s | 0.051593 s | 7.45%遅い |
| stage7_globals | 0.551029 s | 0.546628 s | 0.80%短縮 |
| stage8_aggregates | 0.500438 s | 0.497858 s | 0.52%短縮 |
| wide-globals | 6.396115 s | 6.333606 s | 0.98%短縮 |

専用認識ありでは短いコンパイル全体の差は小さく、ほぼ横ばいと解釈する。
旧認識は残余Lのclearまで包含する一方、新形は終了pointer・残余を保存して出口処理へ渡すため、
周辺処理の費用が残る。比較ベンチの後退を隠さず、汎用BFとしての改善とのトレードオフを保持する。
full自己入力は実行していない。

最終版の`cargo test --release --workspace`は298件成功、既存ignore 1件。
`cargo clippy --release --workspace --all-targets -- -D warnings`も成功。
比較・SubWithBorrowの全unsigned pair、source/CIR、operand保存、入力/出力alias、
任意の真偽値、borrow chain、call frame、および新旧idiomのraw VM照合、終了pointer・残余、
profile counters/sample/exact、圧縮形式、境界/growth/fallbackを検証した。
`verify-selfhost-compressed.py`も全18例と反復数・24-bit境界でIR/BFの出力一致を確認した。
新compilerで生成したcontinuation mapを付けてstage7を実行し、mapなしと出力・論理counter・
native operationsが一致することも確認した。profile範囲によって新形の認識が外れていない。

ログと再現用scriptは`tmp/compare-template/`:
- `final-no-native-bench.jsonl` / `final-no-native-summary.json`: 認識なし。
- `final-native-bench.jsonl` / `final-native-summary.json`: 認識あり。
- `final-workspace-tests.log` / `final-clippy.log`: 最終版のテスト・lint。
- `final-compressed-tests.log` / `map-check.json`: 圧縮出力と実際のcompiler profile mapの照合。
- `final-no-native-bench.py` / `final-native-bench.py`: 短い入力の交互測定。

旧形の`LOOP`定数はinterpreter認識器のfixtureであり、compilerが将来も同じコードを出すという
契約ではない。compilerの出力が変わって認識に一致しなければ通常実行へ戻る。
今回の新形は`SLIDE`のfixtureで別途検証し、旧形の回帰検証も維持する。

### 専用認識のbypass（2026-09-21）

上記の認識なし測定は保存済みの旧interpreterを使用したもの。
その後、同一バイナリで比較認識だけを切り替えられる`--disable-compare`を追加した。
旧形`Compare`・新形`CompareSlide`の両方をparse時に無効化する。
既存の`--disable-remote-transfer`とは独立して指定でき、両方とも既定では認識有効。
RLE・clear・scan・通常のtransfer等の汎用最適化は有効のまま残る。

```sh
# 比較の専用認識だけを無効化
target/release/bf-interpreter --disable-compare --stats --no-progress program.bf

# 比較とRemoteTransferの専用認識を両方無効化
target/release/bf-interpreter --disable-compare --disable-remote-transfer --stats --no-progress program.bf
```

APIでは`RunOptions { disable_compare: true, disable_remote_transfer: true,
..RunOptions::default() }`。実行時の安全条件によるfallbackと異なり、入力値によらず
該当する専用認識を無効にできる。raw/RLE命令数などの論理counterは同じになり、
実際のnative operationsや時間は変わる。

検証: `cargo test --release -p bf-interpreter`の49件が成功。
新旧idiomについて、profileなし/counters/exact/sample・BF/BFCRLE1/BFCRLE2・
RemoteTransfer ON/OFFで比較bypass前後の出力と論理counterを照合した。
CLIでも新旧比較とRemoteTransferの3 fixture×4設定を実行し、出力・論理counter一致と
各flagの独立性を確認した（`tmp/compare-bypass/cli-check.json`）。
`cargo clippy --release --workspace --all-targets -- -D warnings`も成功。full自己入力は未実行。

2026-10-12: Rust bit-PC実験で比較scratchを消費済みPC packetへ一時移動し、通常の関数ABIのScratch0〜3＋Indexへunguarded localをpacking（scalar chunkが減る関数のみ）。arena/compilerの8条件でRLE−0.018〜−2.622%、selfhost未移植。復帰PC paddingは条件によってRLE増のため既定不採用。評価: optimize_logs/RUST_BIT_PC_ABI_PACKING_EVALUATION_20261012.md。

2026-10-12: Rust bit-PC実験でshared portalの内側括弧をtemporary ABI内で閉じ、Conditionをzeroとして旧PC5 fieldsもscalarへ条件付き再利用。動的Anchor16はScan位相による反復増を避け旧配置を維持、固定context/anchor OFFへ追加packing。1850fe5比8条件RLE非増、compiler最大−2.140%、selfhost未移植。評価: optimize_logs/RUST_BIT_PC_ABI_PACKING_EVALUATION_20261012.md続報。

2026-10-12: Rust bit-PC/anchor実験でphase navigationを4×4のGuide/breadcrumbへ階層化（往復fine Scan最大15→6）、動的Anchor16でも旧PC5 fieldsのscalar再利用を既定有効化。9430ce9比arena dynamic RLE−0.592%、compiler dynamic−3.559%/fixed−1.347%、深さ255再帰−7.388%；native operationは増加。selfhost未移植。評価: optimize_logs/RUST_ANCHOR_HIERARCHY_EVALUATION_20261012.md。

2026-10-12: Rust bit-PC実験でACTIVEをallocated context headへ統合し、普通の関数のActive cellもscalarへ再利用（header候補11 cells）。Halt/Abortはheadをclear。81525d3比8条件RLE−0.023〜−0.429%、native operation−0.152〜−0.472%、展開BFも減少。selfhost未変更。評価: optimize_logs/RUST_BIT_PC_CONTEXT_ROLES_EVALUATION_20261012.md。

2026-10-12: Rust bit-PC実験の通常関数Restore/PcLow/Branch固定予約を撤去しconsume済みPC packetへ一時化、portal protocolは別helperで維持。最大14 local lanes。b920c9f比8条件RLE−0.038〜−1.038%、native op減、展開BF＋0.004〜＋0.400%。selfhost未変更。評価: optimize_logs/RUST_BIT_PC_FUNCTION_SCRATCH_EVALUATION_20261012.md。

2026-10-12: Rust bit-PC実験で通常関数Value/outboxを右詰め共有bufferへ統合、local余りを優先し固定関数private payloadも撤去。void返却幅0、最終CIRで受取幅を再計算、公開CIRの独立Valueはbuffer内互換laneで維持。ebc08b0比8条件すべてRLE/native op/BF減、compiler RLE最大−5.919%、3 options ON/fixed−0.384%。selfhost未変更。評価: optimize_logs/RUST_BIT_PC_UNIFIED_OUTBOX_EVALUATION_20261012.md。

2026-10-12: Rust bit-PC実験の通常context chunkを撤去し、必要幅resume PC（最大16bit）＋zero＋余りlocalへ統合、frontier dispatcherのhead/else共用・zero unwindを採用。715efe0比compiler通常RLE−8.27%/−8.21%、3 options ON−0.68%/−0.61%、native op全8条件減、arena dynamic/ONだけRLE＋0.11%。portal protocolは別配置、selfhost未変更。評価: optimize_logs/RUST_BIT_PC_FRONTIER_ABI_EVALUATION_20261012.md。

2026-10-12: Rust bit-PC実験でuniform fixed-origin portal要求をshared accessorから元sourceへ直接pullしroute中継を撤去、root zero契約でclear訪問も省略。自己入力stage1→stage2 RLE−44億（bitのみ−1.56%、nibble/直接比較/anchor併用−5.96%）、展開BF−4.20%/−3.37%、stage2 byte一致。selfhost未変更。評価: optimize_logs/RUST_FIXED_PORTAL_ROUTE_BYPASS_EVALUATION_20261012.md。

2026-10-12: Rust BF backendのbit-PC／frontier ABIをCLIとAPIで既定ONへ。enable/disableと旧experimental aliasを保持、nibble／直接比較／Anchor16は既定OFF、selfhost ABIは未変更。byte依存のprofile／canary／capacity回帰を更新し、direct-call実験のprologue→body原点復帰を修正。515 tests／clippy／fmt成功。評価: optimize_logs/RUST_BIT_PC_DEFAULT_EVALUATION_20261012.md。

2026-10-12: selfhostの4つのIR append helperでheadのarena readを既存instruction-tailのnull判定へ置換（各3 read削除）、mainで採用。自己入力stage2→stage3論理RLE−1.857%、共通入力−1.751%／BF byte一致、native全ON53.986→52.899秒（各1回）。29制御fixture・公開CIR・内部test・固定点一致、IR ABBA wall＋0.344%。評価: optimize_logs/SELFHOST_IR_TAIL_CACHE_EVALUATION_20261012.md。

2026-10-12: Rust内部CIRへ1-cell exchange（入力source／旧値destinationを独立指定）を追加し、bit-PCのread/write/exchangeでportal selectorを共有。takeはnew=0の同じ命令。bit最小例RLE−7.76〜−16.05%、素BF＋6.66〜＋7.81%。exchange未使用compilerは共通化費用でRLE＋0.107%／三option＋0.428%、profile付き展開BF−1.33%／−1.06%、stage2 byte一致。自動融合・selfhost移植は未実装。520 tests／clippy／fmt。評価: optimize_logs/RUST_PORTAL_EXCHANGE_EVALUATION_20261012.md。

2026-10-13: Rustの実験用array-portal内でREAD/WRITE/EXCHANGEのone-hot payloadと既知0 clear省略を採用（既定OFF・selfhost未変更）。page選択後にMODEを一度だけ展開しCall引数とpage搬送の増加を回避。bf8006f比自己入力RLE−0.002445%／−0.007850%、素BF−97,999／−105,064文字、stage2 byte一致、526 tests／clippy／fmt。評価: optimize_logs/RUST_ARRAY_PORTAL_ONE_HOT_EVALUATION_20261013.md。

2026-10-13: Rust実験用array-portalで未使用local portal workspaceの拡大を修正し、固定helperの不要なnibble再分解を回避（既定OFF・selfhost未変更）。従来比RLE＋43.0%→＋1.65%／三option＋13.2%→＋6.66%、素BF−8.62%／−7.51%、native op＋0.20%／＋0.17%。直接stageは素BF約5割増で撤回。自己入力oracle一致、フラグOFF BF全byte一致、449 compiler tests／clippy／fmt。評価: optimize_logs/RUST_ARRAY_PORTAL_REGRESSION_EVALUATION_20261013.md。

2026-10-13: Rust実験用array-portalのlocal request workspaceをアクセス中のhelperへ移し、callerのmode/zero常設slotと不要なroute予約を除去（既定OFF・selfhost未変更）。直前比自己入力RLE−20.34%／三option−1.10%、従来比−19.02%／＋5.48%、素BF−2.05%／−1.95%。mixed local Aggregate fallback・再帰・fixed配置・native/RLE count・oracle・OFF BF一致、451 compiler tests／clippy／fmt。評価: optimize_logs/RUST_ARRAY_PORTAL_TRANSIENT_FRAME_EVALUATION_20261013.md。

2026-10-13: Rustの従来frontier portalでも未使用local struct/array headerと1-cell snapshot予約を除去し既定採用（selfhost未変更）。旧main比自己入力RLE−20.67%／三option−1.19%、素BF−1.16%／−1.09%。公平に揃えた従来版比で実験版はRLE＋2.08%／＋6.75%、BF−9.44%／−8.32%のため既定OFF維持。oracle／測定BF一致、452 compiler tests／clippy／fmt。評価: optimize_logs/RUST_LEGACY_PORTAL_COMPACT_EVALUATION_20261013.md。

2026-10-13: Rust実験array-portalでuniformな固定callerの引数を共有entryから直接pullし、返値をoutgoing laneへ直結（既定OFF・selfhost未変更）。実験版比RLE−2.140%／三option−6.623%、整理済み従来比−0.099%／−0.319%。従来比素BF＋1.688%／＋0.507%、native op＋0.462%／＋0.330%。oracle／OFF BF一致、alias・fixed/dynamic・native/RLE count・532 workspace tests／clippy。評価: optimize_logs/RUST_ARRAY_PORTAL_SHARED_PULL_EVALUATION_20261013.md。

2026-10-13: Rust通常nibble搬送（実験OFFも対象）をslide＋packingからlow/high直接静的countdownへ変更、距離32超だけscratchへstage。自己入力RLE−1.674%、native op−8.498%、展開BF＋3.318%、pointer不変、圧縮BF本体7.03→19.57MBの費用あり。既存nibbleフラグ内、通常OFF BF／oracle一致、535 tests／clippy。selfhost未移植。評価: optimize_logs/RUST_NIBBLE_STATIC_DECOMPOSITION_EVALUATION_20261013.md。

2026-10-13: Rustの共通copy復元、1-cell read scratch、page間搬送とresolver終了時の既知0 clearを省略して既定採用。従来portal自己入力RLE−0.175%／三option−0.269%、native op−2.404%／−1.531%、BF−1.595%／−1.327%、pointer不変。selfhost未移植、536 tests／clippy／oracle。評価: optimize_logs/RUST_SCALAR_PORTAL_NATIVE_RLE_EVALUATION_20261013.md。

2026-10-13: Rust実験array-portalのnibble OFFはbyte／numeric page digitsを保持しcountdownで選択、ONはcaller bit＋btreeを維持。通常自己入力native op−31.696%／RLE＋0.874%、BF−0.375%、frame不変。backend切替flagは維持、selfhost未移植。評価: optimize_logs/RUST_SCALAR_PORTAL_NATIVE_RLE_EVALUATION_20261013.md。

2026-10-13: Rust Boolean搬送を16K以内で個別zero-target transfer、遠距離は共有compact loopへ。実験＋nibble内の全変更比自己入力RLE−1.145%／native op−2.121%／BF−0.601%、frame不変、境界・native/RLE counter一致。新規flagなし、selfhost未移植。評価: optimize_logs/RUST_SCALAR_PORTAL_NATIVE_RLE_EVALUATION_20261013.md。

2026-10-13: Rust実験array-portalで要求集合にないexchangeのMODE展開／payload gateをbyte・bit・localから省略（既存flag内・selfhost未移植）。256-cell kernel native op−0.883%／RLE−0.0429%、native時間差約−0.5%は小さい。旧portalは既に特殊化あり、OFF BF一致、537 tests／clippy／mixed shared exchange検証。評価: optimize_logs/RUST_SCALAR_PORTAL_NATIVE_RLE_EVALUATION_20261013.md。

2026-10-14: Rust実験array-portal＋nibbleに可変幅共有bit分解（配列長から下位1〜6bit、全8bit保持、等間隔flagを既存free window内だけ借用）、既存bit countdownにchild後更新を採用。通常stack最大添字RLE−4.94%／native時間−24.50%、固定はRLE不変／native−23.98%、frame予約不変、538 tests／clippy。selfhost未移植。評価: optimize_logs/RUST_BIT_DECOMPOSE_ADAPTIVE_EVALUATION_20261014.md。

2026-10-14: Rust実験array-portal＋nibbleで等間隔flagが収まらない固定frame向けに下位4bit表16セット＋境界で既知の上位flipを採用（1flag、予約増加なし）。単体RLE−19.90%、固定portal最大添字−5.63%／native時間＋9.81%、素BF＋0.095%／圧縮BF＋22.70%、538 tests／clippy、selfhost未移植。評価: optimize_logs/RUST_BIT_DECOMPOSE_UNROLLED_EVALUATION_20261014.md。

2026-10-14: Rust実験array-portal＋nibbleのunrolled添字分解を内部幅可変のまま6＋2に設定。4＋4比の単体平均RLE−2.482%／圧縮BF＋12.850%、8＋0比RLE＋0.254%／圧縮BF−10.488%。frame／scratch予約不変、portal回帰／clippy／fmt成功、selfhost未移植。評価: optimize_logs/RUST_BIT_DECOMPOSE_SPLITS_EVALUATION_20261014.md。

2026-10-15: Rust両portalの共通数値nibble分解をchild countdown後更新へ変更。自己入力三optionのnative op旧−3.780%／新−3.486%、RLE／raw／生成サイズ／pointer不変、実時間差1%未満で明確な時間改善は未確認。nibble OFF BF全byte不変、538 tests／clippy／fmt、selfhost未移植。評価: optimize_logs/RUST_PORTAL_SIX_TWO_COMPARISON_20261015.md。

2026-10-16: Rust実験array-portalのglobal payloadをpage内連続256cellへ変更し、16cellごとのallocation headを撤去。page選択と論理offsetを維持、local／既定旧portal不変、257cell aggregate fallback・再帰・境界を検証。小kernelのRLE不変／素BF−2.66〜−4.94%、連続搬送改善の土台として既存実験flag内に採用、selfhost未移植。評価: optimize_logs/RUST_GLOBAL_PAGE_PACKING_EVALUATION_20261016.md。

2026-10-16: Rust実験array-portal＋nibbleで、2冪strideの閉じたoffset計算を全256入力・livenessで検証し、元8bit添字を直接shift配置。alignment ONのiterative 3/17/33cell RLE−19.90/−73.74/−54.55%、compiler−0.01741%／圧縮BF−0.31491%、公開CIR維持、selfhost未移植。評価: optimize_logs/RUST_SHIFTED_PORTAL_INDEX_EVALUATION_20261016.md。

2026-10-16: Rust global aggregateのslide搬送を既存実験env `aggregate=slide`として追加（通常既定化保留）。消費する目印をrestoreにも用い、page境界は二つのmoving loop。反復版比3/17/33cell RLE−20.06/−22.93/−24.51%、一括展開比BF約−47%、compiler RLE−0.15337%／BF−2.36277%、selfhost未移植。評価: optimize_logs/RUST_AGGREGATE_SLIDE_EVALUATION_20261016.md。

2026-10-16: Rust実験aggregate=slideの4cell以上でpage間buffer搬送をslide化。転送先0領域を目印として再利用、追加scratchなし。17/33/64cell展開BF−36.17/−54.30/−63.15%、RLE＋0.28〜0.32%、生成量削減として採用。3cell以下とcompiler BF不変、selfhost未移植。評価: optimize_logs/RUST_AGGREGATE_PAGE_SLIDE_EVALUATION_20261016.md。

2026-10-17: Rust新版array portalをlocal-combined／aggregate slide／対応packet slide込みで既定化し、--disable-array-portalで旧版を保持。local payload借用Callの暗黙readを寿命解析へ反映。通常・三optionの自己入力stage2がoracle一致、三option BFは評価済み442.11MB／577.14億RLEと同一。selfhost未移植。評価: optimize_logs/RUST_ARRAY_PORTAL_DEFAULT_EVALUATION_20261017.md。

2026-10-17: Rustの1〜16cell aggregate引数をinline選択後・割り当て前にfield parameterへ分割し、中継snapshotをscalar replacement／copy forwardingで省く最適化を既定採用。固定compiler入力のRLE通常−17.652%／三option−9.780%、native opも減少、public wire／返値規約不変、selfhost backend未移植。評価: optimize_logs/RUST_NODEID_ARGUMENT_COPY_EVALUATION_20261017.md。

2026-10-17: selfhost node_nextのprivate NodeIdを順送りしarena_read中継とoffset再計算を省略（readは3要求のまま）。同じ旧入力のstage2実行RLE−1.753%、新source全段−1.703%、stage2/3固定点一致。Rust field引数化との相互作用でstage1三optionは単独比＋0.323%だが全bootstrap RLE−2.873%、571 tests／clippy／内部test成功。評価: optimize_logs/RUST_NODEID_ARGUMENT_COPY_EVALUATION_20261017.md。

2026-10-17: selfhostの静的local（scalar／field／定数index／aggregate）を一時snapshotへ詰め直さず直接calleeへ保存copyする引数搬送を既定採用。global／計算値は所有snapshotを維持、公開CIR形式不変。固定compiler入力のstage2→3 RLE−9.522%。評価: optimize_logs/SELFHOST_DIRECT_ARGUMENTS_EVALUATION_20261017.md。
2026-10-17: selfhostの構築時に分かるliteral Add/Subと静的localのliteral +=/-=を内部IR_ADD_CONSTANTへまとめ、BFの定数加算へ直接lowering。公開CIRはSet→Addへ展開、全65,536 byte pair確認。直接引数版からRLE追加−0.471%。評価: optimize_logs/SELFHOST_DIRECT_ARGUMENTS_EVALUATION_20261017.md。
2026-10-17: selfhostのreturn cleanupをheader＋関数localの最大使用範囲＋共通outboxへ限定し、書かれない共通frame paddingのclearを省略。共通frame幅とfree frameのzero契約を維持、即値併用版からRLE追加−0.620%。評価: optimize_logs/SELFHOST_DIRECT_ARGUMENTS_EVALUATION_20261017.md。

2026-10-17: selfhostのdirect return-callで全引数評価後の最後の静的local引数だけを消費moveへ。先行する重複／重なりは保存し、CFG全走査なしで寿命を利用。自己入力RLE単独−0.820%、全範囲解析は構築費用で見送り。評価: optimize_logs/SELFHOST_CALL_LIFETIME_EVALUATION_20261017.md。
2026-10-17: selfhostのdirect return-callのVALUE/outbox→local→親inboxを直接forwardへ。public CIRは従来の受信命令＋returnへ展開しwire不変、virtual slot予約は維持。tail消費併用で自己入力RLE−0.893%、全段合計−0.688%。評価: optimize_logs/SELFHOST_CALL_LIFETIME_EVALUATION_20261017.md。
2026-10-17: selfhostの17ページ以上のglobal portalでoffset highも既存nibble flag内の2 digit搬送へ。既存scratchを再利用しheader/frame増なし、16ページ以下・validity/carryはbyteを維持。既存nibble版比自己入力RLE−12.455%／圧縮BF＋0.295%、native op＋18.238%のためflag既定OFFを維持。両mode固定点・public CIR・4096/4097境界確認。評価: optimize_logs/SELFHOST_PORTAL_HIGH_NIBBLE_EVALUATION_20261017.md。

2026-10-19: Rust/selfhostへload/store専用文を追加し、node_name/a/b/c/nextの連続3セルreadを共有portal一要求へ。固定化・通常frame拡張なし、page headerに返却buffer3セルだけ追加。自己入力bit+nibbleは新backend対照1498.38億→1296.99億RLE（−13.441%）、native op−14.992%、BF＋2.015%；byteもRLE−15.130%。4構成固定点・bank/page境界・公開CIR・native/RLE counter・16bit PCを確認。評価: optimize_logs/SELFHOST_SPAN_LOAD_EVALUATION_20261019.md。

2026-10-19: selfhostの3セルstoreも共有accessor一要求へまとめ、node_set_name/a/b/c/nextを共通arena_node_writeへ。load bufferを共用してframe/header追加なし、bank末尾はscalar分割。追加source費用込みで前read版から自己入力bit+nibble1296.99億→1258.67億RLE（−2.955%）／byte2441.69億→2365.34億（−3.127%）、native opも減。圧縮BF＋3.68%／＋4.14%、展開BF＋28.44%／＋24.79%（uncompressed生成時間未測定）。全4設定回帰・4 compiler固定点・CIR・全16bank・16bit PC・586 testsを確認。評価: optimize_logs/SELFHOST_SPAN_STORE_EVALUATION_20261019.md。

2026-10-20: selfhostのscalar/3セルread/storeをdescriptor先行登録・専用callによるregion別共通搬送とpayload slideへ統合。通常Move/slot・activation・header幅を維持し、bit+nibbleの非圧縮自己入力RLE2.621兆→1.836兆（−29.961%）／BF1.385GB→0.952GBで採用。圧縮自己入力RLE＋9.733%、旧い入力＋5.539%の後退も記録。全4設定memory fixture・固定点・全bank・16bit PC・CIR・native/RLE counter確認。評価: optimize_logs/SELFHOST_PORTAL_PLAIN_OUTPUT_EVALUATION_20261020.md。

2026-10-20: selfhostの共有portalをpacket直通Scan・消費済みPC領域のclear省略・ID一括付与・local起点collectへ整理し、通常保存copyの既知0 Restore再clearとBF emitterのoperand再読も除去。byte/bit両規約を維持し、自己入力bit+nibble RLE−1.755%／native op−2.846%／圧縮BF−3.143%、byte RLE−1.547%／native−2.244%／BF−2.850%、非圧縮RLE−0.310%。4設定・invalid span・16bit PC・全byte比較/call/CIR・内部test・fmt/clippy確認。評価: optimize_logs/SELFHOST_PORTAL_SCRATCH_CLEANUP_EVALUATION_20261020.md。

2026-10-20: 実験ブランチのみ、global動的offsetを24bit化しarenaを一本のcell[32][256][256]へ統合。Rustは256³末尾まで、selfhostは2MiB・CIR v3・span・4設定・固定点を確認。自己入力bit+nibble RLE1070.85億→1202.19億（＋12.266%）、展開BF0.95→2.56GBのためmain未採用。容量倍増・PC13→14bitも含む。評価: optimize_logs/SELFHOST_WIDE_GLOBAL_ARRAY_EVALUATION_20261020.md。

2026-10-20: 24bit global実験内で、最後の要求のowned添字3byteを直接消費し、page digit再合成/再分解をcarry時だけに限定、bank境界の重複validity比較を除去。小fixture RLE−21.047%／native時間中央値−8.87%、自己入力RLE1202.19億→1107.13億（−7.907%）、固定旧sourceでも−7.825%。4設定・5cell span・無効bank・16bit PC・公開CIR・固定点・clippy確認。mainは未統合。評価: optimize_logs/SELFHOST_WIDE_GLOBAL_ARRAY_TUNING_20261020.md。

2026-10-21: 24bit global実験内でbyte-aligned添字を最終laneへ直接lowerし、wide slotのnibbleをbit-PC header3/4へ直接搬送。自己入力RLE1107.13億→1074.57億（−2.941%、旧main比＋0.347%）、固定旧source−3.216%、native op−4.803%。小fixture RLE−9.598%／native中央値約−10.62%。4設定・全slot/direct/shared・wide fixed・16bit carry/zero unwind・CIR・固定点・clippy確認。main未統合。評価: optimize_logs/SELFHOST_WIDE_GLOBAL_ARRAY_TUNING_20261021.md。

2026-10-21: 24bit global実験内でbit+nibble wireを16刻み分解へ変更、bank帰路digitのpage搬送と未使用accessor本体を省略。自己入力RLE1074.57億→1052.69億（−2.036%、旧main比−1.696%）、native op−17.121%、展開BF2.564→1.562GB（−39.101%）。動的rawは904.23兆（直前比＋0.714%、旧mainの5.370倍）で課題継続。全4設定・全byte/scratch・16bit PC・span mode・CIR・内部test・固定点・clippy確認、main未統合。評価: optimize_logs/SELFHOST_WIDE_RAW_TRANSPORT_EVALUATION_20261021.md。

2026-10-21: 24bit global実験内でpage/bankの復路digit複製・往路搬送を廃し、選択済みarmが移動先で既知定数を設定。自己入力RLE1052.69億→1047.71億（−0.472%）、展開BF1.562→1.331GB（−14.798%）、native op−0.170%、同一旧source RLE−0.374%。4設定・全256page×5bankの逆順read/direct/shared・16bit PC・CIR・内部test・固定点・clippy確認、main未統合。評価: optimize_logs/SELFHOST_PORTAL_RETURN_CONSTANTS_EVALUATION_20261021.md。

2026-10-21: 24bit global実験内でbankの距離別selectorを二列flagの固定stride Scanへ置換、page/slotをbit搬送。自己入力の展開BF1.331→0.637GB（−52.113%）、RLE1047.71億→1071.24億（＋2.246%）、native op＋10.268%。旧main比は容量倍増のままBF−32.894%／RLE＋0.0368%。サイズ優先の指定で採用、全4設定・全256bank/零化/非0 sentinel・spanとfull-byte加減算・16bit PC・CIR・内部test・固定点・clippy確認、main未統合。評価: optimize_logs/SELFHOST_BANK_SCAN_EVALUATION_20261021.md。

2026-10-21: 24bit global実験内でaccess対象が64bank以上なら、容量・base.lowのcarryに応じたbit分岐＋連続nibble slide搬送へ自動切替。64bank実配列の一様store/readはRLE−10.15〜−45.54%、90%bank0/1でも−1.00〜−17.43%。先頭16bankのみは最大＋10.70%、展開BF例＋21.46%を許容。32/63bankの生成BF・固定旧source RLEは不変、追加実装を含む自己入力RLE＋2.706%／BF＋0.077%。4設定・閾値/carry・16bit PC・内部test・固定点・fmt/clippy確認、main未統合。評価: optimize_logs/SELFHOST_BANK_SCAN_EVALUATION_20261021.md。

2026-10-21: 24bit global実験内でScan/treeのbank値分解をbounded countdownへ共通化。自己入力RLE1100.23→1090.31億（−0.902%）、native op−2.587%、展開BF+0.0423%／圧縮BF+0.8325%、max pointer維持。同一旧source RLE−0.915%、native ABBA平均48.666→48.654秒で実時間は不変。実配列32/64/128bankはzero不変以外改善、小program圧縮BF+13〜16%は許容。全4設定memory・全byte/零化/live PC・全256bank Scan/tree・16bit PC・固定点・内部IR・fmt/clippy確認、main未統合。評価: optimize_logs/SELFHOST_BANK_SCAN_EVALUATION_20261021.md。

2026-10-22: 24bit global実験内でScanの往復guardを既存bank byte/backward flagへ統合し、portal cleanupと3byte収集の既知zero初期化を省略、nibble helper固定引数を縮約。自己入力RLE1090.31→1088.32億（−0.1818%）、native op−0.5165%、展開BF−10,837／圧縮BF−1,171 bytes、max pointer維持。同一旧入力RLE−0.0804%。全4設定memory・全byte dirty/zero scratch・全256bank Scan/tree・16bit PC・header零化oracle・公開CIR・固定点・内部IR・fmt/clippy確認、main未統合。評価: optimize_logs/SELFHOST_BANK_SCAN_EVALUATION_20261021.md。

2026-10-22: 名前internのmove-to-front＋両端hash、scalar IRの18→10cell化とoperand3byte一括read/writeを採用。自己入力bit+nibble RLE1088.32→965.07億（−11.325%）、通常byte2299.55→2016.94億（−12.290%）、native opも減。展開BF＋1.690%／＋2.304%、small large64生成RLE＋0.606%は許容。固定旧入力BF完全一致、4設定memory・名前衝突/診断/macro・公開CIR・全byte/nibble・固定点・内部回帰・fmt/clippy確認。評価: optimize_logs/SELFHOST_REDUNDANT_WORK_EVALUATION_20261022.md。

2026-10-22: struct bufferのload/store・NodeIdのarena順配置、store直後void returnのsnapshot省略、call/returnのframe head迂回とhelper末尾0復帰の削除を採用。自己入力bit+nibble RLE965.07→898.78億（−6.869%）、byte2016.94→1957.36億（−2.954%）、native opも減。展開BF−0.558%／−0.326%、圧縮BF−4.180%／−4.406%。旧compilerの新BF化対照・4設定memory・全byte引数/返値・16bit/255frame・CIR・固定点・Rust594 tests/4ignore・fmt/clippy確認。評価: optimize_logs/SELFHOST_RECORD_DIRECT_FRAME_EVALUATION_20261022.md。

2026-10-22: 命令間のhead復帰省略、call引数の幅/source/destination一括read/write、bit emitterのscratch判定直接式を採用。自己入力bit+nibble RLE898.78→881.57億（−1.915%）、byte1957.36→1912.82億（−2.275%）、native op−3.23%／−3.26%、展開BF−0.211%／−0.108%、圧縮BF−2.083%／−2.190%。旧入力固定・旧compiler新BF化対照・4設定memory・全byte call・fixed・局所制御3,472実行・16bit/255frame・公開CIR一致・内部test両mode・固定点・fmt/clippy確認。評価: optimize_logs/SELFHOST_POINTER_ARGUMENTS_EVALUATION_20261022.md。

2026-10-22: 英字のwrapped区間比較、入力先指定macro、trivia/identifierのlocal cursor・identifier長のlocal化と継続判定の直接式を採用。自己入力bit+nibble RLE881.57→837.96億（−4.947%）、byte1912.82→1802.53億（−5.766%）、native op−6.012%／−1.557%、展開BF−0.0013%／＋0.0070%、圧縮BFは両方微減。旧入力固定の旧BF全byte一致、全256値分類・552 lexer stream/native-RLE・4設定memory・名前/診断/macro・旧BF/CIR一致・内部test両mode・固定点・fmt/clippy確認。評価: optimize_logs/SELFHOST_LEXER_CURSOR_EVALUATION_20261022.md。

2026-10-22: next_tokenのASCII差分selector、recordサイズ判定順、offset 0のkind直接read/write、hex文字加算のliteral RHS化を採用。自己入力bit+nibble RLE837.96→815.21億（−2.715%）、byte1802.53→1745.90億（−3.142%）、native op−2.751%／−3.455%、展開BFは両方約−0.010%、圧縮BFも微減。旧入力固定の旧BF全byte一致、552 lexer stream・全40kind/12境界/2操作/216不正kind・4設定memory・名前/診断/macro・旧BF/CIR一致・内部test両mode・固定点・fmt/clippy確認。評価: optimize_logs/SELFHOST_TOKEN_AND_KIND_EVALUATION_20261022.md。

2026-10-23: local CFG内のwhile(x)／while(x!=0)で静的local cellをguardへ直接使い、条件snapshot・clear・再構築を省略する一般最適化を採用。非圧縮bit+nibble自己入力RLE1.2103兆→853.22億（−92.950%）、実RLE-only execute1185.379→93.636秒、出力hash固定点一致。圧縮bit+nibble＋0.281%／byte−0.065%、IR ABBA wallほぼ同等。3,556実行・公開CIR・fallback旧BF一致・3固定点・内部test両mode・fmt/clippy確認。評価: optimize_logs/SELFHOST_BORROWED_LOOP_GUARD_EVALUATION_20261023.md。
2026-10-23: local CFGの条件を差分＋極性へ一般化し、a!=bのBoolean化／a==b・NOTの反転値生成を省略、while(x!=右即値k)は元localを判定時だけoffsetして借用。全256値のk=7例RLE−99.609%、追加source込み自己入力は圧縮bit+nibble＋1.005%／byte＋1.502%、非圧縮＋0.956%（861.38億、RLE-only execute101.258秒）。汎用化を優先して採用。変数同士の保存copyは残る。3,632実行・全byte組合せ・公開CIR・3固定点・内部test両mode・fmt/clippy確認。評価: optimize_logs/SELFHOST_CONDITION_VALUES_EVALUATION_20261023.md。
2026-10-23: 実験branchで256KiB左向きstack＋anchor近傍の共通global rootを既定OFF flag化。小globalを入口へpackingし、全段の展開BF命令6.45億→1.15億、非圧縮実ファイル643.98→115.63MB、非圧縮RLE861.38→843.59億・RLE-only execute96.464秒／hash固定点一致。圧縮は同source flag OFF比RLE＋7.918%、3固定点・nibble有無のmemory/fixed/overflow・公開CIR・既定BF51fixture一致・内部test・fmt/clippy確認。評価: optimize_logs/SELFHOST_LEFT_STACK_POOL_EVALUATION_20261023.md。
2026-10-23: 左stack実験内で255セル以下のglobal動的アクセスも共通portalへ送り、3セルaggregate/load/storeも共有span化。中核版比で展開BF1.15億→8,174万・圧縮RLE885.54→869.03億。現main比は非圧縮BF643.98→81.88MB（−87.285%）、RLE861.38→838.69億（−2.634%）／RLE-only execute96.808秒、圧縮はRLE＋7.760%（同source flag OFF比＋5.824%）。100本の64KiB配列で展開20.9GB相当→169MB／RLE＋15.14%。固定点4構成・nibble有無memory/fixed/overflow・公開CIR・既定BF51fixture一致・fmt/clippy確認。既定OFF、評価: optimize_logs/SELFHOST_LEFT_STACK_POOL_EVALUATION_20261023.md。
2026-10-23: 左stack実験に大globalのslot0／bank境界alignとcarry不要page digit直接加算を採用（24bit spare不足時はpacked配置）。圧縮自己入力RLE869.03→786.78億（−9.464%）、非圧縮838.69→756.29億（−9.826%）・実RLE-only execute88.796秒、raw BF81.88→82.00MB（＋0.148%）。直接selectorは255/64/16セル上限で比較し保留。4固定点・公開CIR・nibble有無memory/fixed/overflow・padding境界・51fixture既定BF一致・内部test・fmt/clippy確認。既定OFF、評価: optimize_logs/SELFHOST_POOL_ALIGNMENT_EVALUATION_20261023.md。
2026-10-23: 左stack実験のサイズ監査（共有portal/wire58.167%）から、上位帰路page digitのblock入口保持・span widthの2bit化/tree分解省略・加減算の不要buffer搬送・wide低digit16 case削除を採用。非圧縮BF82.00→79.01MB（−3.646%）／RLE756.29→755.66億（−0.083%）、圧縮RLE786.78→786.54億（−0.030%）。大幅案は展開−43.510%／RLE＋3.553%で保留。4固定点・公開CIR・nibble有無memory/fixed/overflow・既定51fixture一致・内部test・fmt/clippy確認。非圧縮はnative statsで集計、既定OFF。評価: optimize_logs/SELFHOST_LEFT_STACK_SIZE_BREAKDOWN_20261023.md。
2026-10-23: 左stack実験内でglobalを上限64KiB・実使用分のみのcompact poolと別heap rootへ配置。二rootで同じselector/accessorを共有し、logical addressは連続・wireはabsolute識別、paddingは24bit spare内。実compact8,456cell（payload4,700）、arena相対bank0。固定旧入力RLE786.54→765.83億（−2.633%）／展開BF78.87→76.28MB（−3.279%）、自己入力は圧縮777.35億（−1.169%）、非圧縮744.46億（−1.482%）／77.24MB。4固定点・memory両設定・left54実行・64KiB/24bit境界・公開CIR・既定51fixture一致・fmt/clippy。既定OFF、評価: optimize_logs/SELFHOST_COMPACT_POOL_EVALUATION_20261023.md。
2026-10-24: 右即値大小比較をIR_LESS_CONSTANT＋bounded countdownへ、returnの消費済み共通outbox再clearを省略、bit位置変換helperをhot箇所だけmacro化。圧縮自己入力RLE777.35→758.35億（−2.445%）、非圧縮744.46→737.11億（−0.986%）、非圧縮BF77.24→77.11MB（−0.168%）。左stack OFF／nibble OFFも改善、公開CIRは既存Set/Lessへ展開。4固定点・byte/bit全pair/副作用境界・33cell返値再利用・CIR・memory/loop/内部回帰・fmt/clippy。hex変換/隣接移動結合は悪化し不採用。評価: optimize_logs/SELFHOST_INSTRUCTION_REVISIT_EVALUATION_20261024.md。
2026-10-24: 型検査済みconst/enum/lenの右辺を既存即値表現へ渡し、通常bit contextのBoolean/NOT/negate/SLIDE入口で既知zero scratch11..14の再clearを省略（byte/raw portalは初期化維持）。圧縮自己入力RLE758.35→749.24億（−1.201%）、非圧縮737.11→728.27億（−1.200%）、BF77.11→76.86MB（−0.330%）。4固定点・byte/bit全byte/型診断/副作用/shadowing/公開CIR・memory/loop/内部回帰・fmt/clippy。反転countdown統合は自己入力＋0.142%で不採用。評価: optimize_logs/SELFHOST_CONSTANT_SCRATCH_EVALUATION_20261024.md。
2026-10-24: selfhost製CIRのarena/call監査から、名前文字比較を既存loadで3byte単位へ変更。固定旧入力の名前要求192,490→77,633、arena read1,101,046→986,189・write列/BF一致。自己入力RLEはleft+nibble749.24→728.59億（−2.756%）、他3設定も−2.0〜−3.8%、native op減。4固定点・3,621境界/不一致case・CIR・名前/診断/lexer/left回帰・594test・fmt/clippy。調査VM hookは撤去。評価: optimize_logs/SELFHOST_CIR_ARENA_AUDIT_20261024.md。
2026-10-29: bit-PCのCall/Return/Goto・future scratch entry・共有wireをoutgoing packetへ直接接続してframe往復を除去。既存同入力compile RLEはOFF−0.297%／ON−0.386%、source込み自己入力は＋0.0509%／−0.0665%でほぼ横ばい。圧縮BF−2.006%／−1.849%、展開BF−3.375%／−2.834%、native op微減。追加解析・runtime cellなし、2固定点・左右/byte/fixed/16bit/portal/CIR/overflow/profile回帰を確認。評価: optimize_logs/SELFHOST_PACKET_HANDOFF_EVALUATION_20261029.md。

2026-10-31: Rust左stackの末端route予約・遠距離nibble分解表・連続payloadの直接slide・wide専用page headerを縮小。自己入力の展開BFはnibble単独142.2→106.6MB（−25.0%）／RLE−0.024%、nibble OFF96.8→77.8MB／RLE−0.431%。3option・region OFFは162.7→126.8MB／RLE＋0.079%。既存flag内、selfhost実装は未変更。6生成物とCLI一致・634 tests・clippy/fmt確認。評価: optimize_logs/RUST_NIBBLE_COMPACTION_EVALUATION_20261031.md。

2026-10-31: Rustにselfhost型uniform frameを選択式で追加（既定OFF）。全関数共通W116・13bit、flat locals／aggregate・短命packet scratch・使用領域のみreturn clearで、同一入力のanchor OFF D16比RLE−47.69%／−27.57%／−33.52%（通常／nibble／nibble＋直接比較）。展開BF＋21.43%／＋13.08%／＋9.39%、既存anchor併用版には未勝利。3生成物一致・native/RLE counter回帰・公開CIR・clippy/fmt確認、selfhost実装は未変更。評価: optimize_logs/RUST_UNIFORM_FRAME_EVALUATION_20261031.md。

2026-10-31: Rustの定数右辺SubWithBorrowを、6＋2 bit分解・定数境界tree・差分のbit同時再構成へ変更（既存nibble flag内、動的frontier用）。順序変更前の同一入力でもuniform＋直接比較895.04→855.32億／旧D16＋3option849.13→809.42億RLE、4生成物一致。全byte pair・全入出力alias・native/RLE counter一致、追加常設cellなし、selfhost変更なし。評価: optimize_logs/RUST_BTREE_BOUNDS_EVALUATION_20261031.md。

2026-10-31: Rust pool範囲検査をbank→page→slotの短絡treeへ変更し、常時valid／zero境界を簡略化。bit判定と合わせてuniform＋nibble＋直接比較895.04→800.16億（−10.60%）、旧D16＋3option849.13→754.30億（−11.17%）。展開BF＋1.185%／＋0.589%、uniform native単発38.69→34.92秒。順序変更はnibble OFFにも適用（1525.68→1422.19億）。5生成物一致・全byte/alias・24bit範囲/不正span/近傍保持・651 tests・clippy/fmt確認、selfhost未変更。評価: optimize_logs/RUST_BTREE_BOUNDS_EVALUATION_20261031.md。

2026-10-31: Rustの共有pool slice検査を`--disable-pool-bounds-checks`で省略可能にした（既定ON、範囲外は生成BF上のUB）。同一compiler入力はuniform＋nibble＋直接比較800.16→780.82億（−2.417%）、旧D16 3option754.30→735.16億。既定BF3本とOFF時のstage2 3本がbyte一致、source／公開CIR・有効span／alias・native/RLE・653 tests・clippy/fmt確認。selfhost実装は未変更。評価: optimize_logs/RUST_POOL_BOUNDS_FLAG_EVALUATION_20261031.md。

2026-10-31: Rust wide portalでpage nibbleの再構成／再分解、消費済みheader clear、dead offsetの復帰更新、不要な返値snapshotを削減。範囲検査OFFの同一compiler入力はuniform＋nibble＋直接比較780.82→719.23億（−7.888%）、D16 3option735.16→673.27億（−8.419%）RLE。展開BF微減、max pointer不変、stage2 byte一致・654 tests・clippy/fmt、selfhost未変更。評価: optimize_logs/RUST_WIDE_PORTAL_RESUME_EVALUATION_20261031.md。

2026-10-31: Rust共有poolでdead offsetの更新用resumeと、base加算／carryで変化しない添字byteのprivate snapshotを省略。検査OFFのuniform＋nibble＋直接比較719.23→673.17億（−6.405%）、D16 3option673.27→627.11億（−6.856%）RLE、検査ONでも−6.223%／−6.636%。展開BF微減・max pointer不変・6出力一致、scalar alias／非frame index／page-bank carryを含む656 tests・clippy/fmt確認。right-default BFとselfhost実装は不変。評価: optimize_logs/RUST_POOL_REQUEST_FORWARDING_EVALUATION_20261031.md。

2026-11-01: Rust wide portalの応答を動的callerの共通返値領域へ直接搬送し、空helperのデータ再clearと小poolの未使用上位index引数を省略。検査OFFのuniform＋nibble＋比較673.17→663.86億（−1.383%）、D16 3option627.11→616.35億（−1.716%）RLE、検査ONでも−1.344%／−1.664%。展開BF微減・max pointer不変・12出力一致、閾値／不正上位byte／outbox保存を含む657 tests・clippy/fmt確認。right-default BFとselfhost実装は不変。評価: optimize_logs/RUST_WIDE_PORTAL_DIRECT_RESULT_EVALUATION_20261101.md。

2026-11-01: Rust pool範囲検査の最後のbyteで、上限1〜31を「x <= bound」から「x < bound+1」のCompare一回へ簡略化し、不要な差分／borrow／等値分岐を省略。0／255の既存簡略化と、大きい上限の定数btree経路は維持する。元indexとslice検査の契約は保持、整数oracle・欠損byte mask・24bit境界を確認。selfhost未変更。評価: optimize_logs/RUST_PORTAL_POST_LOWERING_CLEANUP_EVALUATION_20261101.md。

2026-11-01: Rust wide portalのterminal resumeを同じ関数の空Returnへ融合し、既存aggregate転送省略を有効化。scalarも末尾local Copy→Returnを直接source返却にし、global副作用／計算suffix／実験bindingのmaterializationは維持する。検査OFFの同一入力はuniform＋nibble＋比較663.86→656.68億、D16 3option616.35→608.96億RLE。9形状のscalar oracle／native・RLEと既存wide回帰を確認、展開BFは数KB増。selfhost未変更。評価: optimize_logs/RUST_PORTAL_POST_LOWERING_CLEANUP_EVALUATION_20261101.md。

2026-11-01: Rust最終virtual CIRでglobal複数セルportalの末尾field→temp Copyを、双方deadかつpayload非aliasの場合に省略（inline cost trialは従来1-cellのみ）。検査OFFの同一入力はuniform＋nibble＋比較656.68→646.60億、D16 3option608.96→598.88億RLE。今回3変更全体では起点616.35→598.88億（−2.834%）、検査ON635.96→615.20億（−3.266%）。6出力一致・page carry／live offset／payload overlapを含む659 tests・clippy/fmt確認、selfhost未変更。評価: optimize_logs/RUST_PORTAL_POST_LOWERING_CLEANUP_EVALUATION_20261101.md。

2026-11-01: Rust動的wide portalの返値を既存nibble flag内で8本のbitへ分解し、最大30→8往復へ削減。検査OFFのD16 3option598.88→579.42億（−3.250%）、uniform＋nibble＋比較646.60→623.75億（−3.534%）RLE。展開BF＋0.460%／＋0.433%、frame・scratch幅不変。全256値native/RLE counter・6出力一致・659 tests・clippy/fmt確認、selfhost未変更。評価: optimize_logs/RUST_WIDE_PORTAL_RESPONSE_BITS_EVALUATION_20261101.md。

2026-11-01: Rust動的wide portalのbit応答で、resolverが既に0へ戻した9セルworkspaceの再clearを省略。D16 3option・検査OFF579.42→578.89億RLE（−0.09025%）、4設定すべて52,291,872 RLE／native op削減、展開BF−312文字・scratch/frame幅不変。nibble OFF BF不変、全256値／page-bank後始末を含む659 tests・clippy/fmt・生成物一致を確認。selector再分岐／bit保存copyは不採用、selfhost未変更。評価: optimize_logs/RUST_WIDE_SELECTOR_AND_ZERO_EVALUATION_20261101.md。

2026-11-01: Rust uniform frameのwide portal要求で、256セル以内のsourceから直接countdownしてnibbleを生成し、中間byte bridgeを省略。共有helperのindex／store payloadだけに限定し、通常copyはサイズ優先経路を維持。検査OFFのuniform623.23→599.07億RLE（−3.877%）、展開BF＋1.232%・native op−0.715%、frame/max pointer不変。全byte反復・live index・page/bank境界を含む660 tests／clippy/fmt、D16等5生成BF不変・stage2一致。selfhost未変更。評価: optimize_logs/RUST_UNIFORM_STACK_GAP_EVALUATION_20261101.md。

2026-11-01: Rust uniformに既存Anchor16 flagを対応し、16 activation単位のScan（W116で1856 cells）とW間隔のphase guide／breadcrumbを共有実装で有効化。nibble＋比較・検査OFF599.07→547.13億RLE（−8.669%）、従来D16＋Anchor16比−5.487%、検査ONも563.10億。native opはuniform単体比＋38.97%／D16比−5.40%、展開BF＋72.54%を許容する選択式。D16とのnative交互中央値38.20→36.02秒（−5.71%）。既存7 BF不変・新3出力一致、再帰phase境界／全byte／公開CIRを含む661 tests・clippy/fmt。selfhost未変更。評価: optimize_logs/RUST_UNIFORM_ANCHOR16_EVALUATION_20261101.md。

2026-11-01: Rust wide要求の直接nibble分解をuniform以外のframeにも一般化（source-scratch距離256以内、既存nibble flag内）。D16自己入力RLE578.89→576.72億（−0.376%）、展開BF＋0.110%／native op−0.138%。10幅×Anchor有無＋調整後10幅＋小型2入力を比較し、24のRLE−0.572%にBF＋10.024%で既定16を維持。16/24/uniformのnative交互中央値37.87/37.77/34.79秒。幅13種・深い再帰・native/RLE counterを含む662 tests・clippy/fmt、全出力一致、selfhost未変更。評価: optimize_logs/RUST_FRAME_WIDTH_SWEEP_EVALUATION_20261101.md。

2026-11-01: Rust通常frontier frameの静的aggregateをresume余白／scalar-outbox領域へ詰め、left pooled経路の短命route scratchをconsume済みPC packetへ移動、未使用scalar/outbox paddingのreturn clearを省略。D16 576.72→564.07億RLE（−2.193%）／126.85→123.19MB、D64 577.83→553.77億（−4.164%）／199.67→179.54MB。必要なpredicate guardと動的local portalの整列を維持し、非整除幅の複数page丸めも修正。小型arena D16 RLE+1.23%は記録、668 tests・clippy/fmt・全5 stage2一致、selfhost未変更。評価: optimize_logs/RUST_FRAME_PACKING_EVALUATION_20261101.md。

2026-11-01: Rust left frontierの小activationで右詰めoutboxをresume chunkへ共有（返値offset不変）、1page local selectorをfield実配置へ対応し、確保数が減る配列だけresume/scalar領域へ配置。D32で125/342関数、D64で163/342関数のchunk削減。自己入力D16 564.07→562.35億RLE、D32 555.76→552.30億／141.98→140.46MB、D64 553.77→548.80億／179.54→175.39MB。小入力の位相差・非既定D128のサイズ増例は記録。674 tests（workspace673＋追加1）・clippy/fmt・全5 stage2一致、selfhost未変更。評価: optimize_logs/RUST_RESUME_OUTBOX_AND_LOCAL_ARRAY_PACKING_EVALUATION_20261101.md。

2026-11-01: Rust通常frontierで比較用4セルbankをscalar配置後のresume余白へ移し、guardを含めた占有末尾・outbox非重複・return cleanupを管理。D64で127/342関数、D128で141/342関数のchunk削減。自己入力D64 548.80→547.96億RLE／175.39→171.94MB、D128 548.32→546.10億／247.95→237.24MB。uniform BF不変（547.13億／216.21MB）、D16 BF不変、小型arena D32の位相増と微小サイズ増は記録。676 tests・clippy/fmt・全5 stage2一致、selfhost未変更。評価: optimize_logs/RUST_RESUME_COMPARE_BANK_PACKING_EVALUATION_20261101.md。

2026-11-01: Rust pool loweringの一律8slot scratch予約を、生成body/base加算/offset更新resume/validity branchが実参照する上限へ縮小。arena_cell_readはscalar11→3、常設35→27セルでD32 2→1chunk。以前Anchor位相微増で見送った案を再評価し採用。自己入力D16 562.35→562.12億RLE、D32 551.45→551.11億、D64 547.96→547.71億、uniformも546.88億へ更新。677 tests（workspace676＋追加1）・clippy/fmt・全6出力一致、selfhost未変更。評価: optimize_logs/RUST_ARENA_CELL_FRAME_AUDIT_EVALUATION_20261101.md。

2026-11-01: Rust frontierの隣接比較bankで不変zeroだけを共有（2bank 8→7セル、5bank 20→16セル）、value/flag/PC/head/outboxを保護。自己入力D16 562.12→560.33億RLE（−0.317%）／123.03→122.60MB、D64 547.71→547.21億／171.85→171.13MB、native opも減少。uniformにも同条件で適用し546.73億／215.93MBへ更新。679 tests・clippy/fmt・全6 stage2一致・最終BF再生成一致、selfhost未変更。評価: optimize_logs/RUST_SHARED_COMPARE_ZERO_EVALUATION_20261101.md。

2026-11-01: Rust通常left frontierでcalleeのsaved resume末尾scalar返値をresumeまで残し、caller outbox中継を省略。既存home交換のみでframe/guard/outbox不変、単一返値slot・全caller即消費・単一predecessor限定。自己入力D16 560.33→559.92億RLE（−0.0733%）／122.60→122.57MB、D64 547.21→546.65億／171.13→171.19MB、native op減。全5出力一致、681 tests・clippy/fmt、selfhost未変更。評価: optimize_logs/RUST_CALLEE_RETAINED_RESULT_EVALUATION_20261101.md。

2026-11-01: Rust通常left frontier＋nibble有効時の1..64cell aggregate返値を既存callee fieldへ残し、unique resumeのscratch不要prefixが直接消費。free領域のunwind/head/portal pending保護、複数Returnの既存home選択・部分fallback・多段forward・重複range保護に対応。AggregateCopy/ReturnのRestore clearを保存copyまで遅延。自己入力D16 559.92→552.97億RLE（−1.241%）／122.57→122.78MB、D64 546.65→537.80億（−1.620%）／171.19→171.14MB、native op減・frame/Scan不変。3opt OFF強制ONもRLE減だがnative中央値16.46→16.74秒のためnibbleに付随。685 tests・clippy/fmt・全出力一致、selfhost未変更。評価: optimize_logs/RUST_CALLEE_RETAINED_AGGREGATE_EVALUATION_20261101.md。

2026-11-02: Rustのleft stack（256KiB予約）と拡張tapeをCLI/API既定へ変更し、compiler/interpreterに`--limited-tape`を追加。uniform・nibble・直接比較・anchor16は既定OFF、通常frame幅16、bit-PC/static frames/region emission/pool/境界検査はONを維持。1cell aggregate storeのscalar helper引数を修正、旧right専用binding試験はleftで通常region経路を使用。selfhost未変更。評価: optimize_logs/RUST_LEFT_STACK_DEFAULT_ADOPTION_20261102.md。

2026-11-02: Rust内部CIRへoffset付きNonzero定数選択を追加し、仮想CIR／公開CIR adapter／backend入口で真偽値化を正規化。旧Copy＋Branch matcher到達時panicで既存690 tests通過後に削除。last-use／alias入力のその場判定と安全な数値一時値の畳み込みで、自己入力の既定RLE2402.80→2336.54億（−2.757%）、RLE向け552.97→550.86億（−0.382%）、native op・展開BFも減少。最終696 tests・clippy/fmt・viewer build、stage2 byte一致。公開wire形式・selfhost未変更。評価: optimize_logs/RUST_CIR_NONZERO_EVALUATION_20261102.md。

2026-11-02: Rust BF後段で既知zero上のclear／loopを除去し、通常dynamic left frontierはfresh frameからCIRのdirty集合を追跡してReturn cleanupを省略。復帰copy省略は実際のprefixとbody一致で証明、portal／fixed／region等は従来cleanup。通常native op−1.896%・clear−10.737%、RLE向け550.86→550.13億（−0.1333%）・clear−9.488%、展開BF微減。frame／Scan歩数／Transfer反復数不変、native中央値13.964→13.934秒はほぼ同等。706 tests・clippy/fmt、stage2一致、既定採用、selfhost未変更。評価: optimize_logs/RUST_KNOWN_ZERO_CLEAR_EVALUATION_20261102.md。

2026-11-02: Rust BFのloop入口zeroをback edgeの再確立／一回限りのguard消費まで追跡し、fresh tapeのprogram初期化clearも限定省略。小さい入力のclear12→7か所／圧縮BF192→172 bytes、自己入力は通常native op−0.3695%／RLE向け550.13→549.98億（−0.02748%）。frame・Scan歩数・Transfer反復不変、711 tests・clippy/fmt、stage2一致、既定採用、selfhost未変更。評価: optimize_logs/RUST_LOOP_ZERO_CLEARS_EVALUATION_20261102.md。

2026-11-02: Rust BF後段でtransfer loopを維持した既知byte追跡とbalanced loop終了後のscratch zero保持を採用。自己入力RLE向け549.975→549.933億（−0.007742%）／clear−0.518%、通常native op−0.154%／展開BF−0.250%。動的Transfer反復・Scan歩数・frame不変、加算列への置換はnative op増のため保存のみ。715 tests・clippy/fmt・全出力一致、selfhost未変更。評価: optimize_logs/RUST_BF_TRANSFER_FACTS_EVALUATION_20261102.md。

2026-11-03: Rustで入口・末尾の同じNonzeroによる構造化whileを元のlocal scalar＋biasで直接制御し、body入口と出口で元値を復元。条件用copy／Boolean化を省き、Boolean guardが読まれる場合の値も維持。小例の圧縮BF172→89 bytes／RLE−66.30%、自己入力は通常・RLE向けとも生成BFと全実行指標不変。717 tests・clippy/fmt、既定採用、selfhost未変更。評価: optimize_logs/RUST_DIRECT_WHILE_GUARD_EVALUATION_20261103.md。

2026-11-08: Rust共有global poolの2〜8cell payloadを消費済みslot bitでslide化するサイズ試作を`BFC_EVAL_WIDE_PAYLOAD_SLIDE=1`で保存。3cell一括kernelは展開BF−45〜51%／RLE＋0.08〜0.15%、自己入力RLE向け122.17→120.56MB／RLE＋0.0304%／native op＋0.1098%、追加frameなし・既定OFF。両mode719 tests・clippy/fmt・全出力一致、selfhost未変更。評価: optimize_logs/RUST_WIDE_PAYLOAD_SLIDE_EVALUATION_20261108.md。
