const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const test = require("node:test");
const vm = require("node:vm");

const source = fs.readFileSync(path.join(__dirname, "DLA_Translate.js"), "utf8");
const start = source.indexOf("    // English is longer than the Japanese it replaces");
const end = source.indexOf("    // Text that a window draws at once", start);
assert(start > 0 && end > start);

const LETTER = 10;
const ROW = 40;
const SPEECH = "Each of these made up words is here to fill the rows of a window.";

function show(japanese, english, { rows = 4 } = {}) {
    function Window_Base() {}
    Window_Base.prototype.obtainEscapeCode = () => "";
    function Window_Message() {
        this.contents = { fontSize: 28, height: rows * 36 };
    }
    Window_Message.prototype = Object.create(Window_Base.prototype);
    Object.assign(Window_Message.prototype, {
        textWidth: text => [...text].length * LETTER,
        convertEscapeCharacters: text => text.replace(/\\/g, "\x1b"),
        lineHeight: () => 36,
        contentsWidth: () => ROW * LETTER + 8,
        newLineX: () => 0,
        resetFontSettings() {},
        updatePlacement() {},
        startMessage() {},
    });
    const message = { _texts: [english], _dlaTranslated: true, _dlaJapanese: japanese };
    const context = { IS_MZ: false, codeLength: () => 1, Window_Base, Window_Message, $gameMessage: message };
    vm.runInNewContext(source.slice(start, end), context);
    new Window_Message().startMessage();
    return message._texts[0].split("\n");
}

const drawn = line => line.replace(/\x1b[A-Z]+\[\d+\]/gi, "");

test("a name alone on the first line keeps it when the English lost the line break", () => {
    const lines = show("\\C[3]【アキ】\\C[0]\n元の台詞", `\\C[3][Aki]\\C[0] ${SPEECH}`);
    assert.equal(lines[0], "\\C[3][Aki]\\C[0]");
    assert.equal(lines.slice(1).map(drawn).join(" "), SPEECH);
    assert(lines.slice(1).every(line => drawn(line).length <= ROW));
});

test("the name heads every page a long speech needs", () => {
    const lines = show("【アキ】\n元の台詞", `【Aki】\n${SPEECH} ${SPEECH} ${SPEECH}`);
    assert(lines.length > 4);
    lines.forEach((line, at) => assert.equal(line === "【Aki】", at % 4 === 0, `row ${at}: ${line}`));
    assert.equal(lines.filter(line => line !== "【Aki】").join(" "), `${SPEECH} ${SPEECH} ${SPEECH}`);
});

test("a page has the rows the window shows", () => {
    const lines = show("【アキ】\n元の台詞", `[Aki] ${SPEECH} ${SPEECH} ${SPEECH}`, { rows: 3 });
    lines.forEach((line, at) => assert.equal(line === "[Aki]", at % 3 === 0, `row ${at}: ${line}`));
});

test("the speech keeps the line breaks the English has", () => {
    const lines = show("【案内】\n一つ目\n二つ目", "[Guide]\nThe first.\nThe second.");
    assert.deepEqual(lines, ["[Guide]", "The first.", "The second."]);
});

test("a first line with more than the name keeps the English's own first line", () => {
    const lines = show("【アキ】（小声）\n元の台詞", `Aki (whispering)\n${SPEECH}`);
    assert.equal(lines[0], "Aki (whispering)");
    assert.equal(lines.slice(1).join(" "), SPEECH);
});

test("a message without a name is wrapped as one text", () => {
    assert.equal(show("元の台詞\n続き", SPEECH).join(" "), SPEECH);
    assert.equal(show("【アキ】元の台詞", `[Aki] ${SPEECH}`).join(" "), `[Aki] ${SPEECH}`);
    assert.equal(show(null, `[Aki] ${SPEECH}`).join(" "), `[Aki] ${SPEECH}`);
});

test("a heading with nothing under it stays as it is", () => {
    assert.deepEqual(show("【状態】\n", "[Status]"), ["[Status]"]);
});
