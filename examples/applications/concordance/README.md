# Concordance

Run [the script](main.flx) from the repository root:

```sh
flux run-hir examples/applications/concordance/main.flx
```

Lowercase the [synthetic corpus](../../data/corpus.txt), split on its listed
punctuation and whitespace, then count words. This tokenizer is for the
fixture, not Unicode word segmentation. The script prints an alphabetical
index and a frequency ranking: `rain` leads with three hits, then `follows`,
`sun` and `wind` tie in alphabetical order. See the
[manifest](../../manifest.json) for the full output.
