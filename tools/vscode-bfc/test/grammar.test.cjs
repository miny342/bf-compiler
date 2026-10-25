const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const { before, test } = require('node:test');
const textmate = require('vscode-textmate');
const oniguruma = require('vscode-oniguruma');

const root = path.resolve(__dirname, '..');
let grammar;

before(async () => {
  const wasm = fs.readFileSync(require.resolve('vscode-oniguruma/release/onig.wasm'));
  await oniguruma.loadWASM(wasm.buffer.slice(wasm.byteOffset, wasm.byteOffset + wasm.byteLength));
  const registry = new textmate.Registry({
    onigLib: Promise.resolve({
      createOnigScanner: patterns => new oniguruma.OnigScanner(patterns),
      createOnigString: value => new oniguruma.OnigString(value),
    }),
    loadGrammar: async () => textmate.parseRawGrammar(
      fs.readFileSync(path.join(root, 'syntaxes/bfc.tmLanguage.json'), 'utf8'),
      'bfc.tmLanguage.json',
    ),
  });
  grammar = await registry.loadGrammar('source.bfc');
});

function tokens(source) {
  let state = textmate.INITIAL;
  return source.split(/\r?\n/).flatMap(line => {
    const result = grammar.tokenizeLine(line, state);
    state = result.ruleStack;
    return result.tokens.map(token => ({
      text: line.slice(token.startIndex, token.endIndex),
      scopes: token.scopes,
    }));
  });
}

function hasScope(result, text, scope) {
  assert.ok(result.some(token => token.text === text && token.scopes.includes(scope)),
    `${JSON.stringify(text)} should have ${scope}: ${JSON.stringify(result)}`);
}

test('BFC keywords, builtins, numbers and operators', () => {
  const result = tokens('const cell Max = 255; void main() { if (input() != 0xFF) output(42); else while (!0) return; abort(); output_str("ok"); load(a, b); store(b, a); len(a); }');
  for (const word of ['if', 'else', 'while', 'return', 'abort']) hasScope(result, word, 'keyword.control.bfc');
  for (const word of ['input', 'output', 'output_str', 'load', 'store', 'len']) hasScope(result, word, 'support.function.builtin.bfc');
  hasScope(result, 'Max', 'variable.other.constant.bfc');
  hasScope(result, '255', 'constant.numeric.decimal.bfc');
  hasScope(result, '0xFF', 'constant.numeric.hex.bfc');
  hasScope(result, '!=', 'keyword.operator.bfc');
});

test('user types, enum variants, methods and macros', () => {
  const result = tokens('enum Kind { Empty, Literal = 0x2a }\nstruct node { cell value; }\nmacro print(value) { output(value); }\nnode[2] nodes; Kind kind = Kind::Literal; nodes[0].value = 1; nodes[0].advance(2); print!(kind);');
  hasScope(result, 'Kind', 'entity.name.type.enum.bfc');
  hasScope(result, 'Empty', 'constant.other.enum.bfc');
  hasScope(result, 'Literal', 'constant.other.enum.bfc');
  hasScope(result, 'node', 'entity.name.type.struct.bfc');
  hasScope(result, 'node', 'entity.name.type.bfc');
  hasScope(result, 'advance', 'entity.name.function.bfc');
  hasScope(result, 'value', 'variable.other.member.bfc');
  hasScope(result, 'print', 'entity.name.function.preprocessor.bfc');
  hasScope(result, '!', 'entity.name.function.preprocessor.bfc');
});

test('fixed is special only inside attributes; keyword prefixes are identifiers', () => {
  const result = tokens('attribute(/* context */ fixed)\ncell fixed = 0; cell output_buffer; cell while_running;');
  hasScope(result, 'fixed', 'support.constant.attribute.bfc');
  assert.equal(result.filter(token => token.scopes.includes('support.constant.attribute.bfc')).length, 1);
  for (const token of result.filter(token => /output_buffer|while_running/.test(token.text))) {
    assert.deepEqual(token.scopes, ['source.bfc']);
  }
});

test('comments hide syntax, span lines and do not nest', () => {
  const result = tokens('// if input() 日本語\r\n/* enum Hidden {\r\n/* not nested */ cell visible;');
  assert.ok(result.some(token => token.text.includes('日本語') && token.scopes.includes('comment.line.double-slash.bfc')));
  assert.ok(result.some(token => token.text.includes('enum Hidden') && token.scopes.includes('comment.block.bfc')));
  hasScope(result, 'cell', 'storage.type.bfc');
  assert.ok(!result.some(token => token.scopes.includes('entity.name.type.enum.bfc')));
});

test('quoted literals protect comment markers and handle escapes', () => {
  const result = tokens(String.raw`cell[] text = "// /* if \n\r\t\0\\\'\"\x1b"; cell ch = '\x41'; cell bad = '\q';`);
  for (const escape of [String.raw`\n`, String.raw`\r`, String.raw`\t`, String.raw`\0`, String.raw`\\`, String.raw`\'`, String.raw`\"`, String.raw`\x1b`, String.raw`\x41`]) {
    hasScope(result, escape, 'constant.character.escape.bfc');
  }
  hasScope(result, String.raw`\q`, 'invalid.illegal.escape.bfc');
  assert.ok(!result.some(token => token.scopes.some(scope => scope.startsWith('comment.'))));
  const recovered = tokens('cell[] text = "unfinished\nvoid main() {}');
  hasScope(recovered, 'void', 'storage.type.bfc');
});

test('tokenize the selfhost sources without leaving a comment, string or enum open', () => {
  const sources = path.resolve(root, '../../selfhost');
  const files = fs.readdirSync(sources, { recursive: true })
    .filter(file => file.endsWith('.bfc'));
  assert.ok(files.length > 0);
  for (const file of files) {
    let state = textmate.INITIAL;
    for (const line of fs.readFileSync(path.join(sources, file), 'utf8').split(/\r?\n/)) {
      state = grammar.tokenizeLine(line, state).ruleStack;
    }
    assert.equal(state.depth, 1, `${file}: an unterminated grammar region remains`);
  }
  console.log(`Tokenized ${files.length} selfhost .bfc files`);
});
