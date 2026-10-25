# BFC Language for VS Code

`.bfc` ファイルを BFC として認識し、シンタックスハイライトを有効にする VS Code 拡張です。
仕様はリポジトリのルートにある `LANGUAGE.md` に合わせています。

- コメント、文字列・文字リテラルとエスケープ、10 進・16 進整数
- `cell` / `void`、制御構文、定数宣言、組み込み操作
- struct / enum の宣言、`Enum::Variant`、型名、関数・メソッド呼び出し
- マクロ定義と `name!()`、`attribute(fixed)`
- 括弧・引用符の補完、括弧内のインデント、行・ブロックコメントの切り替え

配色は利用中のカラーテーマに従います。構文に基づく色分けのため、別の場所で定義された
型・定数のすべての参照を識別するものではありません。補完候補、定義ジャンプ、
コンパイルエラーの表示、フォーマッターは含みません。
実行時の JavaScript や追加の常駐プロセスは使用しません。

## インストール

### 1. インストール用ファイルを作る

Node.js 22.8 以降と npm が必要です。リポジトリのルートで以下を実行します。
初回の `npm ci` では開発用ツールをダウンロードするため、ネット接続が必要です。

```sh
cd tools/vscode-bfc
npm ci --ignore-scripts
npm run package
```

同じディレクトリに **`bfc-language-0.1.1.vsix`** ができます。
すでにこのファイルがある場合は、作成を省略して次へ進めます。
VSIX のインストール後、拡張の利用に Node.js や npm は必要ありません。

### 2. VS Code にインストールする

1. VS Code を開きます。
2. `Ctrl+Shift+P`（macOS は `Cmd+Shift+P`）でコマンドパレットを開きます。
3. **`Extensions: Install from VSIX...`**（日本語表示では「拡張機能: VSIX からのインストール...」）を選びます。
4. `tools/vscode-bfc/bfc-language-0.1.1.vsix` を選びます。
5. `.bfc` ファイルを開くと、右下の言語モードが **BFC** になり、色が付きます。
   再読み込みを求められた場合は、その案内に従ってください。

ターミナルで `code` コマンドが使える場合は、手順 2〜4 の代わりに次のコマンドでもインストールできます。
リポジトリのルートで実行してください。

```sh
code --install-extension tools/vscode-bfc/bfc-language-0.1.1.vsix
```

WSL / SSH / Dev Container を利用中でも、拡張は VS Code の UI 側で動作します。
GUI のファイル選択で VSIX が見つからない場合は、その接続先を開いている VS Code の
統合ターミナルから上記の `code --install-extension` を実行してください。

### 色が付かない場合

右下が「プレーンテキスト」や別の言語になっていたら、クリックして **BFC** を選びます。
既存のファイル関連付けが優先される場合は、VS Code の設定 JSON に次を追加します。
既存の `files.associations` がある場合は、その中に `"*.bfc": "bfc"` を追加してください。

```json
{
  "files.associations": {
    "*.bfc": "bfc"
  }
}
```

拡張機能一覧で **BFC Language** が有効になっていることも確認してください。
削除するときは、拡張機能一覧の **BFC Language** の歯車から「アンインストール」を選びます。

## 開発・検証

```sh
npm ci --ignore-scripts
npm test
npm run package
```

テストは VS Code と同じ TextMate / Oniguruma エンジンで代表的な構文と
`selfhost/` 以下の `.bfc` ソースをトークン化します。
VSIX には grammar、言語設定、説明書、拡張マニフェストだけを含め、開発依存を含めません。
`node_modules/` と生成した `.vsix` は Git 管理対象外です。

参考: [VS Code のシンタックスハイライト](https://code.visualstudio.com/api/language-extensions/syntax-highlight-guide)、
[VSIX のインストール](https://code.visualstudio.com/docs/configure/extensions/extension-marketplace#_install-from-a-vsix)。
