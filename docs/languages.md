# Languages

Every language tinyasr has a model for. A server recognizes the ones whose model is installed: the defaults
(`uz`, `ru`, `en`) come with `SADO_LANGS=uz,ru,en`; add more with `SADO_LANGS=uz,ru,en,de,tr` or `sado pull de tr`.
Use the code (or a short name) as `lang`. A model holds several languages, so pulling one also installs its
neighbours (`de` brings `fr`).

Short names: `uz` = `uz-Latn`, `uz-cyrl` = `uz-Cyrl`, `uz-mix` = `uz-Latin-Russian` (Uzbek in Latin, Russian words
in Cyrillic), `zh` = `zh-Hans`, `no` = `no-Bokmål`, `nn` = `no-Nynorsk`, `ku` = `ku-Kurmanji`, `ckb` = `ku-Sorani`,
`sr-latn` = `sr_latn`.

Accuracy per language (word error rate on FLEURS and Common Voice): [tinyasr benchmark](https://dkaraush.github.io/tinyasr/benchmark.html).

| Language | Code (`lang`) | Model | Download |
|---|---|---|---|
| Afrikaans | `af` | `nl-sv-no-da-is-af` | 38 MB |
| Albanian | `sq` | `ro-sq` | 37 MB |
| Amharic | `am` | `am` | 37 MB |
| Arabic (Algerian) | `ar-DZ` | `ar` | 31 MB |
| Arabic (Egyptian) | `ar-EG` | `ar` | 31 MB |
| Arabic (Gulf) | `ar-Gulf` | `ar` | 31 MB |
| Arabic (Iraqi) | `ar-IQ` | `ar` | 31 MB |
| Arabic (Levantine) | `ar-Levantine` | `ar` | 31 MB |
| Arabic (Libyan) | `ar-LY` | `ar` | 31 MB |
| Arabic (Mauritanian) | `ar-MR` | `ar` | 31 MB |
| Arabic (Modern Standard) | `ar` | `ar` | 31 MB |
| Arabic (Moroccan) | `ar-MA` | `ar` | 31 MB |
| Arabic (Sudanese) | `ar-SD` | `ar` | 31 MB |
| Arabic (Tunisian) | `ar-TN` | `ar` | 31 MB |
| Arabic (Yemeni) | `ar-YE` | `ar` | 31 MB |
| Armenian | `hy` | `ka-hy` | 37 MB |
| Assamese | `as` | `gu-bn-pa-si-or-as` | 38 MB |
| Azerbaijani | `az` | `tr-az` | 31 MB |
| Bashkir | `ba` | `tt-ba` | 38 MB |
| Belarusian | `be` | `be` | 37 MB |
| Bengali | `bn` | `bn` | 36 MB |
| Bosnian | `bs` | `bg-sr-hr-bs-sl-mk` | 37 MB |
| Bulgarian | `bg` | `bg-sr-hr-bs-sl-mk` | 37 MB |
| Burmese | `my` | `my` | 36 MB |
| Cantonese | `yue` | `yue` | 40 MB |
| Chinese (Simplified) | `zh-Hans` | `zh` | 37 MB |
| Chinese (Traditional) | `zh-Hant` | `zh` | 37 MB |
| Croatian | `hr` | `bg-sr-hr-bs-sl-mk` | 37 MB |
| Czech | `cs` | `pl-cs-sk` | 32 MB |
| Danish | `da` | `nl-sv-no-da-is-af` | 38 MB |
| Dutch | `nl` | `nl-sv-no-da-is-af` | 38 MB |
| English | `en` | `en-ru-uk` | 33 MB |
| Estonian | `et` | `hu-fi-et` | 38 MB |
| Finnish | `fi` | `hu-fi-et` | 38 MB |
| French | `fr` | `fr-de` | 32 MB |
| Georgian | `ka` | `ka-hy` | 37 MB |
| German | `de` | `fr-de` | 32 MB |
| Greek | `el` | `el` | 36 MB |
| Gujarati | `gu` | `gu-bn-pa-si-or-as` | 38 MB |
| Hebrew | `he` | `he` | 38 MB |
| Hindi | `hi` | `hi-mr-ur` | 32 MB |
| Hindi (Devanagari only) | `hi-Deva` | `hi-mr-ur` | 32 MB |
| Hungarian | `hu` | `hu-fi-et` | 38 MB |
| Icelandic | `is` | `nl-sv-no-da-is-af` | 38 MB |
| Indonesian | `id` | `id-ms` | 31 MB |
| Italian | `it` | `en-es-it-pt` | 32 MB |
| Japanese (Hiragana) | `ja-Hira` | `ja` | 39 MB |
| Japanese (Kanji + Kana) | `ja` | `ja` | 39 MB |
| Japanese (Katakana) | `ja-Kana` | `ja` | 39 MB |
| Kannada | `kn` | `ta-te-kn-ml` | 39 MB |
| Kazakh | `kk` | `kk-ky` | 38 MB |
| Khmer | `km` | `en-km` | 30 MB |
| Korean | `ko` | `ko` | 38 MB |
| Kurdish (Kurmanji) | `ku-Kurmanji` | `ku` | 37 MB |
| Kurdish (Sorani) | `ku-Sorani` | `ku` | 37 MB |
| Kyrgyz | `ky` | `kk-ky` | 38 MB |
| Lao | `lo` | `th-lo` | 37 MB |
| Latvian | `lv` | `lt-lv` | 37 MB |
| Lithuanian | `lt` | `lt-lv` | 37 MB |
| Macedonian | `mk` | `bg-sr-hr-bs-sl-mk` | 37 MB |
| Malay | `ms` | `id-ms` | 31 MB |
| Malayalam | `ml` | `ta-te-kn-ml` | 39 MB |
| Marathi | `mr` | `hi-mr-ur` | 32 MB |
| Marathi (Devanagari only) | `mr-Deva` | `hi-mr-ur` | 32 MB |
| Mongolian | `mn` | `mn` | 37 MB |
| Norwegian (Bokmål) | `no-Bokmål` | `nl-sv-no-da-is-af` | 38 MB |
| Norwegian (Nynorsk) | `no-Nynorsk` | `nl-sv-no-da-is-af` | 38 MB |
| Odia | `or` | `gu-bn-pa-si-or-as` | 38 MB |
| Persian | `fa` | `fa` | 36 MB |
| Polish | `pl` | `pl-cs-sk` | 32 MB |
| Portuguese | `pt` | `en-es-it-pt` | 32 MB |
| Punjabi | `pa` | `gu-bn-pa-si-or-as` | 38 MB |
| Romanian | `ro` | `ro-sq` | 37 MB |
| Russian | `ru` | `en-ru-uk` | 33 MB |
| Serbian (Cyrillic) | `sr` | `bg-sr-hr-bs-sl-mk` | 37 MB |
| Serbian (Latin) | `sr_latn` | `bg-sr-hr-bs-sl-mk` | 37 MB |
| Sinhala | `si` | `gu-bn-pa-si-or-as` | 38 MB |
| Slovak | `sk` | `pl-cs-sk` | 32 MB |
| Slovenian | `sl` | `bg-sr-hr-bs-sl-mk` | 37 MB |
| Spanish | `es` | `en-es-it-pt` | 32 MB |
| Swedish | `sv` | `nl-sv-no-da-is-af` | 38 MB |
| Tajik | `tg` | `tg` | 37 MB |
| Tamil | `ta` | `ta-te-kn-ml` | 39 MB |
| Tatar | `tt` | `tt-ba` | 38 MB |
| Telugu | `te` | `ta-te-kn-ml` | 39 MB |
| Thai | `th` | `th-lo` | 37 MB |
| Turkish | `tr` | `tr-az` | 31 MB |
| Turkmen | `tk` | `tk` | 37 MB |
| Ukrainian | `uk` | `en-ru-uk` | 33 MB |
| Urdu | `ur` | `hi-mr-ur` | 32 MB |
| Uzbek (Cyrillic) | `uz-Cyrl` | `uz` | 34 MB |
| Uzbek (Latin) | `uz-Latn` | `uz` | 34 MB |
| Uzbek + Russian (Uzbek in Latin, Russian in Cyrillic) | `uz-Latin-Russian` | `uz` | 34 MB |
| Vietnamese | `vi` | `vi` | 37 MB |

Models: [https://github.com/dkaraush/tinyasr](https://github.com/dkaraush/tinyasr) at commit `fcb04d3b46fd`, checked against their git hashes on download.
