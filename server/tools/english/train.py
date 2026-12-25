"""Makes the English data of `slovar-core` (crates/core/data/english/): run again only to change it.

    cd backend && uv run --with spacy python ../server/tools/english/train.py

Speaking's vocabulary score needs each word's part of speech and dictionary form. spaCy gave both,
for 100 MB of memory in the server. What it knows is distilled here into two small files the program
reads in place, without loading anything:

- `lexicon.tsv`: the words of spaCy's lemma tables (WordNet's, MIT) and the CEFR lists, sorted, with
  the parts of speech each can be and its level as each;
- `irregular.tsv`: its table of irregular forms;
- `tagger.bin`: an averaged perceptron taught by spaCy's own answers on English prose (nothing a
  learner wrote), one signed byte for each of nine kinds of word in each hashed feature.

It ends by comparing scores with the Python scorer on `answers.txt`, which it is never taught."""

import ast, csv, random, re, sys, sysconfig
from collections import Counter, defaultdict
from pathlib import Path

import numpy as np
import spacy
import yaml

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
OUT = HERE.parents[1] / "crates/core/data/english"
KINDS = ["o", "p", "n", "N", "v", "V", "a", "A", "r"]
# other, a name, noun and its plural, verb and its other forms, adjective and its degrees, adverb
BUCKETS = 1 << 15
LEVELS = ["A1", "A2", "B1", "B2", "C1", "C2"]
TABLES = {"noun": "n", "verb": "v", "adj": "a", "adv": "r"}
CEFR = {"noun": "n", "verb": "v", "vern": "v", "adjective": "a", "adverb": "r"}

nlp = spacy.load("en_core_web_sm", disable=["parser", "ner"])


def tables():
    lookups = nlp.get_pipe("lemmatizer").lookups
    index, exc = lookups.get_table("lemma_index"), lookups.get_table("lemma_exc")
    # word -> kinds it can be; word -> {kind or '*': level}
    can, level = defaultdict(set), defaultdict(dict)
    for table, kind in TABLES.items():
        for word in index[table]:
            if word.isascii() and word.isalpha() and word == word.lower():
                can[word].add(kind)
    data = ROOT / "backend/app/services/speaking/data"
    for name in ("cefrj-vocabulary-profile-1.5.csv", "octanove-vocabulary-profile-c1c2-1.0.csv"):
        for row in csv.DictReader((data / name).open(encoding="utf-8")):
            for variant in row["headword"].split("/"):
                word, pos, cefr = variant.strip().lower(), row["pos"].strip(), row["CEFR"].strip()
                if cefr not in LEVELS or " " in word or not word:
                    continue
                value = LEVELS.index(cefr)
                for kind in filter(None, ("*", CEFR.get(pos))):
                    level[word][kind] = min(value, level[word].get(kind, 9))
    with (OUT / "lexicon.tsv").open("w") as f:
        for word in sorted({*can, *level}, key=lambda w: w.encode()):
            levels = "".join(f"{k}{level[word][k] + 1}" for k in "*nvar" if k in level[word])
            f.write(f"{word}\t{''.join(sorted(can[word]))}\t{levels}\n")
    lines = []
    for table, kind in TABLES.items():
        for form, lemmas in exc[table].items():
            if form.isalpha():
                lines.append(f"{form}/{kind}\t{' '.join(lemmas)}\n")
    (OUT / "irregular.tsv").write_text("".join(sorted(lines, key=lambda w: w.encode())))
    # What a word can be, as the tagger's hint: an irregular form counts as its capital.
    hint = {word: "".join(sorted(kinds)) for word, kinds in can.items() if kinds}
    for table, kind in TABLES.items():
        for form in exc[table]:
            if form.isalpha() and form.isascii():
                hint[form] = "".join(sorted({*hint.get(form, ""), kind.upper()}))
    return hint


def kind_of(token):
    pos, tag = token.pos_, token.tag_
    if pos == "PROPN":
        return "p"
    if pos == "NOUN":
        return "n" if token.morph.get("Number") == ["Sing"] else "N"
    if pos == "VERB":
        base = token.morph.get("VerbForm") == ["Inf"] or tag in ("VB", "VBP")
        return "v" if base else "V"
    if pos == "ADJ":
        return "a" if token.morph.get("Degree") == ["Pos"] else "A"
    return "r" if pos == "ADV" else "o"


def hashed(text):
    h = 0xCBF29CE484222325
    for b in text.encode():
        h = ((h ^ b) * 0x100000001B3) & 0xFFFFFFFFFFFFFFFF
    return (h ^ (h >> 32)) % BUCKETS


SPLIT = re.compile(r"[A-Za-z]+(?:['’][A-Za-z]+)?|\d+|[^\sA-Za-z\d]")
_NT = re.compile(r"^(.+?)(n['’]t|['’](?:s|m|re|ve|ll|d))$", re.I)


def tokens(text):
    """As the Rust does: words, their contracted ends apart, numbers, single signs."""
    out = []
    for m in SPLIT.finditer(text):
        word = m.group()
        parts = _NT.match(word)
        out += [parts[1], parts[2]] if parts else [word]
    return out


def features(words, i, one, two, can):
    def low(k):
        return words[k].lower() if 0 <= k < len(words) else "^" if k < 0 else "$"

    def kinds(k):
        w = low(k)
        if w in can:
            return can[w]
        for end in ("s", "ed", "ing", "er", "ly", "d"):
            if w.endswith(end) and w[: -len(end)] in can:
                return end + can[w[: -len(end)]]
        return "?"

    w, raw = low(i), words[i]
    shape = "X" if raw[:1].isupper() else "x"
    first = "1" if i == 0 or words[i - 1] in ".!?" else "0"
    return [
        f"w{w}", f"s{w[-3:]}", f"t{w[-2:]}", f"c{shape}{first}", f"k{kinds(i)}",
        f"1{one}", f"2{two}{one}", f"p{low(i - 1)}", f"q{low(i - 2)}", f"n{low(i + 1)}",
        f"m{low(i + 2)}", f"e{low(i + 1)[-3:]}", f"1w{one}{w}", f"pk{low(i - 1)}|{kinds(i)}",
        f"kn{kinds(i)}|{kinds(i + 1)}", f"1k{one}{kinds(i)}", f"1s{one}{w[-3:]}", f"nw{w}|{low(i + 1)}",
    ]  # fmt: skip


def prose():
    """English sentences found on this computer: the app's own cards and texts, and documentation."""
    for deck in ("a1-a2", "b1-b2", "c1"):
        for word in yaml.safe_load((ROOT / "content" / deck / "words.yaml").read_text()):
            if word.get("example"):
                yield 3, word["example"]
    for article in (ROOT / "web/public/reading").glob("*.json"):
        if article.name != "index.json":
            text = article.read_text()
            for found in re.findall(r'"((?:[^"\\]|\\.){40,})"', text):
                yield 2, re.sub(r"<[^>]+>|\\.", " ", found)
    import pydoc_data.topics as topics

    docs = list(topics.topics.values())
    seen = 0
    for path in sorted(Path(sysconfig.get_paths()["stdlib"]).rglob("*.py")) + sorted(
        Path(sysconfig.get_paths()["purelib"]).rglob("*.py")
    ):
        if seen > 6_000_000:
            break
        try:
            tree = ast.parse(path.read_text(encoding="utf-8"))
        except (SyntaxError, UnicodeDecodeError, ValueError):
            continue
        for node in ast.walk(tree):
            if isinstance(node, ast.Module | ast.FunctionDef | ast.ClassDef):
                if doc := ast.get_docstring(node):
                    docs.append(doc)
                    seen += len(doc)
    known = set()
    for doc in docs:
        for paragraph in re.split(r"\n\s*\n", doc):
            flat = " ".join(paragraph.split())
            # Sentences of plain words only: no code, no lists.
            for sentence in re.split(r"(?<=[.!?]) ", flat):
                if (
                    re.fullmatch(r"[A-Z][A-Za-z,;:'’ -]+[.!?]", sentence)
                    and 6 <= sentence.count(" ") <= 40
                    and sentence not in known
                ):
                    known.add(sentence)
                    yield 1, sentence


TALK = """\
I like {n}s. | I really like {a} {n}s because they are {a}. | My {n} is {a}. | My {n} is very {a} and I {v} it {r}.
I don't like {n}s, but my friend likes them. | We usually go to the {n} by bus. | I {v} my {n} every day.
In my opinion, {n}s are more {a} than {n}s. | First of all, I would like to talk about my {n}.
When I was a child, I wanted to {v} a {n}. | Last year I went to a {a} {n} with my family. | I think that {n} is {a}.
If I had more time, I would {v} more {n}s. | It is like a {n}, but {a}. | There are many {a} {n}s in my city.
There is a {n} near my house, so I can {v} there. | She works as a {n} and she loves it. | I have been to {n}s many times.
Usually I wake up early, take a shower and {v} the {n}. | My brother always {v}s the {n} after work.
Well, I guess it depends on the {n}. | You know, people {v} too much nowadays. | I feel {a} when I {v} {n}s.
He told me that the {n} was {a}. | I am learning how to {v} a {n}. | We spent two weeks there and it was {a}.
They {v}ed the {n} and then they left. | I {v}ed a lot when I was young. | I am {v}ing a {n} right now.
The most {a} thing is the {n}. | It helps me to {v} better. | I saw a {n} yesterday and I felt {a}.
My favourite {n} is about a {a} {n}. | I read it a year ago and I still remember the {n}. | It takes me an hour to {v}.
I listen to music when I {v}. | Everybody should {v} at least once. | Nobody wants to {v} without {n}s.
I didn't {v} it because the {n} was too {a}. | On the other hand, some {n}s are {a}. | I hope I will {v} it one day.
I started to {v} five years ago. | I am good at {n}s, but I am not good at {v}ing. | I have to {v} hard for my {n}.
The food is good and the people are {a}. | I met a lot of {a} people there. | We were {a} but happy.
I gave him a {n} and he said thank you. | We ate {a} {n}s and drank tea. | I wrote a {n} to my sister.
I like watching films, especially {a} ones. | Children {r} {v} {n}s. | It was the best {n} of my life.
I prefer {n}s to {n}s. | My parents live in a {a} {n}. | I'm keen on {n}s. | I'd rather {v} at home.
What I like most is the {n}. | I work in a {n} and my work is {a}. | I use my phone to {v} {n}s."""


def talk(rng, count):
    """Everyday sentences as learners say them, with words from the CEFR lists: nobody's own."""
    words = defaultdict(list)
    data = ROOT / "backend/app/services/speaking/data/cefrj-vocabulary-profile-1.5.csv"
    for row in csv.DictReader(data.open(encoding="utf-8")):
        word, kind = row["headword"].split("/")[0].strip(), CEFR.get(row["pos"].strip())
        if kind and word.isalpha() and word.islower():
            words[kind].append(word)

    def fill(found):
        kind, end = found.groups()
        word = rng.choice(words[kind])
        if end == "s":
            if word.endswith("y") and word[-2] not in "aeiou":
                return word[:-1] + "ies"
            return word + ("es" if word.endswith(("s", "x", "ch", "sh")) else "s")
        if end:
            return (word[:-1] if word.endswith("e") else word) + end
        return word

    templates = [t.strip() for t in TALK.replace("\n", " | ").split(" | ")]
    for _ in range(count):
        # Two or three together, as in an answer.
        some = rng.sample(templates, rng.randint(1, 3))
        yield re.sub(r"\{([nvar])\}(ing|ed|s)?", fill, " ".join(some))


def taught(texts):
    """(words, kinds) for each text, where both cut it into the same words."""
    for doc in nlp.pipe(texts, batch_size=200):
        words = tokens(doc.text)
        theirs = [t for t in doc if not t.is_space]
        if [t.text for t in theirs] == words:
            yield words, [KINDS.index(kind_of(t)) for t in theirs]


def train(data, can, rounds=6):
    weights = np.zeros((BUCKETS, len(KINDS)))
    total, stamp, step = np.zeros_like(weights), np.zeros_like(weights), 0
    rng = random.Random(7)
    for n in range(rounds):
        rng.shuffle(data)
        right = seen = 0
        for words, gold in data:
            one = two = "^"
            for i, want in enumerate(gold):
                found = [hashed(x) for x in features(words, i, one, two, can)]
                got = int(weights[found].sum(axis=0).argmax())
                step += 1
                seen += 1
                right += got == want
                if got != want:
                    for k, by in ((want, 1.0), (got, -1.0)):
                        for x in found:
                            total[x, k] += (step - stamp[x, k]) * weights[x, k]
                            stamp[x, k] = step
                            weights[x, k] += by
                two, one = one, KINDS[got]
        print(f"round {n + 1}: {right / seen:.4f}", flush=True)
    total += (step - stamp) * weights
    return total / step


def main():
    OUT.mkdir(parents=True, exist_ok=True)
    can = tables()
    rng = random.Random(3)
    texts = list(prose())
    general = [t for by, t in texts if by == 1]
    rng.shuffle(general)
    weighted = [t for by, t in texts if by > 1 for _ in range(by)] + general[:26_000]
    weighted += talk(rng, 9_000)
    data = list(taught(weighted))
    print(len(weighted), "texts,", len(data), "kept,", sum(len(w) for w, _ in data), "words")
    weights = train(data, can)
    scale = 127 / np.abs(weights).max()
    small = np.clip(np.round(weights * scale * 2), -127, 127).astype(np.int8)
    (OUT / "tagger.bin").write_bytes(small.tobytes())
    held = [line for line in (HERE / "answers.txt").read_text().splitlines() if line]
    right = seen = 0
    wrong = Counter()
    for words, gold in taught(held):
        one = two = "^"
        for i, want in enumerate(gold):
            found = [hashed(x) for x in features(words, i, one, two, can)]
            got = int(small[found].astype(int).sum(axis=0).argmax())
            seen += 1
            right += got == want
            if got != want:
                wrong[(words[i], KINDS[want], KINDS[got])] += 1
            two, one = one, KINDS[got]
    print(f"on answers it never saw: {right}/{seen} = {right / max(seen, 1):.4f}")
    print(wrong.most_common(60))


if __name__ == "__main__":
    main()
