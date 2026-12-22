# Archive format

An archive folder contains:

```text
nature/
├── index.json    # the index (version 1)
├── index.html    # the offline gallery, if enabled
├── images/       # kept originals
└── review/       # originals to review
```

Files are named by the SHA-256 of their bytes, for example
`images/3ffd93ff…b5.jpg`. A numeric suffix (`-1`) is added only if an unrelated
file already uses the name. Writes are atomic: an interrupted run never leaves a
partial index or image.

### File names

```text
images/3ffd93ff…b5-1.jpg
└──┬─┘ └────┬────┘ │ └┬┘
 folder  SHA-256   │  format: jpg, png, gif, webp, bmp
 images  = the     │
 review  image ID  only if the plain name was taken
```

## `index.json`

```json
{
  "version": 1,
  "source": "https://yandex.com/images/search?text=Macro+photography+nature",
  "entries": [
    {
      "source": "https://yandex.com/images/search?text=Macro+photography+nature",
      "url": "https://example.com/photo.jpg",
      "sha256": "3ffd93ff…",
      "bytes": 482113,
      "mime": "image/jpeg",
      "width": 1600,
      "height": 1067,
      "image_type": "still",
      "status": "keep",
      "path": "images/3ffd93ff….jpg",
      "reasons": [],
      "notes": [],
      "evaluation": null
    }
  ],
  "aliases": [
    { "source": "…", "url": "https://mirror.example/photo.jpg", "sha256": "3ffd93ff…" }
  ],
  "similar": {
    "3ffd93ff…": ["9a1c…", "b07e…"]
  }
}
```

How the parts refer to each other:

```text
entries[] ──► sha256 ◄── aliases[]   other URLs with the same bytes
   │            ▲
   │ path       └─────── similar     seed ID → similar IDs
   ▼
images/ or review/
```

| `status` | Folder | `path` |
| --- | --- | --- |
| `keep` | `images/` | The file |
| `review` | `review/` | The file |
| `discard` | None | `null` |

### Fields

| Field | Meaning |
| --- | --- |
| `source` | The results page the archive was first created from. |
| `entries` | One record per distinct file, in the order they were archived. |
| `entries[].source` | The results page this original came from. |
| `entries[].status` | `keep`, `review`, or `discard`. |
| `entries[].path` | The local file, or `null` for discarded entries. |
| `entries[].reasons` | Why a file failed the local file rules. |
| `entries[].notes` | Other notes, such as evaluation failures or a deletion in the gallery. |
| `entries[].evaluation` | The model’s answer, when evaluation is enabled. |
| `aliases` | Other URLs whose bytes matched an existing entry. |
| `similar` | Seed image ID → IDs of its similar images, in discovery order. |

Known URLs, including aliases and discarded entries, are skipped on later runs.

Pictures added with [search by image](../guide/similar-images#search-by-image)
have the URL `upload:<id>`, a note with the original file name, and, when they
started the archive, a top-level `source` of `upload:<file name>`.
