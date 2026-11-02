---
name: bf-continuation-listing
description: bfcompilerで最適化後の実BFを関数名・continuation ID・元ソース行付きで一覧化し、特定ソース行が複数continuationへ分かれる理由を調べるときに使う。
---

# Continuation別の実BF調査

リポジトリrootから作業する。既存の`scripts/dump-continuation-bf.py`とcompilerのprofileを使う。
既存成果物を読むだけで済む依頼なら、まずその`listing/index.json`と個別ページを調べる。
再生成時は入力source・compilerの版・codegen optionを記録し、成果物は新しい`tmp/`配下へ出す。
過去の日付のartifactや、過去のcontinuation IDを現在のコンパイル結果へ流用しない。

## 対象と生成

Rust生成stage1かselfhost生成stage2か、通常設定かRLE向けかを区別する。
この手順で直接生成するのはRust compilerのBF。selfhost独自profileをv1 mapとして扱わない。
Rustのbuildが必要なら`cargo build --release -p bf-compiler`。実行ファイルは`target/release/bfc`。

通常のBFC sourceでは次を使う。複数sourceを直接渡すこともできる。

```sh
target/release/bfc --profile-granularity continuation \
  --profile-map-output tmp/RUN/program.map.json program.bfc > tmp/RUN/program.bf
python3 -B scripts/dump-continuation-bf.py \
  --bf tmp/RUN/program.bf --map tmp/RUN/program.map.json \
  --output-dir tmp/RUN/listing
```

`RUN`は新しい作業先に置き換え、先に作成する。BFは非圧縮で出す。
profile mapのrangeは展開命令番号なので、圧縮BFをそのままbyte sliceしてはいけない。

従来のRust stage1自己入力比較と同じRLE向けoptionが必要なときは、以下を追加する。
userが指定した比較条件があればそちらを使う。

```text
--enable-nibble-transfer --enable-inplace-compare --enable-anchor-bank
--disable-static-frames --disable-region-emission --disable-pool-bounds-checks
```

production selfhost sourceを連結して使う場合は、同梱の[scripts/prepare_source.py](scripts/prepare_source.py)でsourceと元ファイル対応を作れる。
repo rootから`python3 -B SKILL_DIR/scripts/prepare_source.py --output-dir tmp/RUN/source`を実行する。
既定は`profile --enable-nibble-transfer`で、実際のconcat出力と各部品の完全一致を確認する。
生成した`compiler.bfc`を入力にし、dump時に`--source-map tmp/RUN/source/source-map.json`を追加する。
一致しなければ`scripts/concat-stage2-compiler.sh`の現在の選択規則を確認し、誤ったsource対応で進めない。

## 一覧を読む

- `listing/README.md`が索引、`index.json`が機械可読metadata。関数名・ID・source行で絞る。
- Raw BFは8命令だけの実コード。counted BFとページ内previewは読みやすさのための別表記。
- region emission等の非連続部分は別part。元の全体BF内のbyte範囲を維持し、単純連結しない。
- IDは論理continuation／生成入口IDであり、PC packetのdense rankとは限らない。
- sourceは代表位置。inline後は関数名とcallee側のsource行が並ぶ場合もある。
- 共有portal／accessorの生成本文も調べる。`abi.dispatch.case.*`の配下すべてをdispatcher選択費用とみなさない。

## 同じsource行のcontinuation分割を説明する

必要なら、同じ入力・frontend optionで`bfc --cir-output tmp/RUN/program.cir.json ...`を別途実行する。
このoptionはBFを出さないので、一覧生成のコマンドとは分ける。
該当IDのbodyとterminator、前後の辺、calleeの関数名を見て、call/resume・短絡評価・合流・portalを区別する。
source行が同じという理由だけで、処理が複製されたと判断しない。
通常設定ではregion emissionが複数IDを一度に実行するため、ID数をdispatcher訪問回数とみなさない。
BFを読みたい依頼にはBFへのリンクを返し、CIRは分割理由を裏付けるために使う。

生成後は各partが全体BFの記録範囲と一致すること、掲載bytes＋除外共有bytesが全体長になることを確認する。
既存結果と比較するなら、optionと入力の一致を確かめ、実行RLEとnative opと静的BFサイズを分けて説明する。
単なる一覧作成のために長いselfhost実行やRLE-only計測を始める必要はない。
返答には索引と数個の具体例へのリンク、対象compilerとoptionを添える。
