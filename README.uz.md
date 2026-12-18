# Sado

**O'zbek, rus, ingliz va yana 70 dan ortiq til uchun ovozni matnga aylantiruvchi server. U o'zingizning
serveringizda ishlaydi.**
- Bitta Docker konteyner kifoya.
- GPU ham, bulut ham kerak emas. Daqiqa uchun to'lov yo'q.
- Ovoz serveringizdan tashqariga chiqmaydi.
- Fayllar HTTP orqali, jonli ovoz WebSocket orqali yuboriladi. Vaqt belgilari bilan matn qaytadi.
- Go SDK, Telegram helper va AI agentlar uchun MCP tool'lar bilan birga keladi.

[English](README.md) · [API](docs/api.md) · [Tillar](docs/languages.md) · [AI agentlar uchun](CLAUDE.md)

```bash
docker run -d --name sado -p 7272:7272 -v sado-models:/models ghcr.io/javohir-a/sado
curl -F file=@ovoz.ogg http://localhost:7272/v1/transcribe
```

## Nimasi yaxshi

- **O'zbek tili uchun alohida ishlangan.**
  - Uch xil yozuvni beradi:
    - lotin, rasmiy imlo bilan (oʻ gʻ sh ch);
    - kirill;
    - aralash (`uz-mix`): o'zbekchasi lotinda, ruscha so'zlari kirillda. Toshkentda odamlar aynan shunday
      gapiradi.
  - O'zbek, rus va ingliz tillaridan qaysi biri gapirilayotganini o'zi aniqlaydi.
- **Oddiy protsessorda tez ishlaydi.**
  - 4 yadroda 26 soniyalik o'zbekcha-ruscha ovozli xabar 0.9 soniyada matnga aylanadi.
  - Jonli rejimda odam gapirib turgan paytdayoq matn chiqib boradi.
- **Yengil.**
  - Har bir til modeli taxminan 35 MB.
  - Standart sozlama (uz, ru, en) taxminan 160 MB operativ xotira oladi, eng yuqori yuklamada 400 MB.
- **Maxfiy.** Hamma narsa konteyner ichida ishlaydi.

## Serverni ishga tushirish

```bash
KEY=$(docker run --rm ghcr.io/javohir-a/sado key)   # ilovalaringiz uchun kalit

docker run -d --name sado --restart unless-stopped \
  -p 7272:7272 -v sado-models:/models \
  -e SADO_API_KEYS=$KEY \
  ghcr.io/javohir-a/sado
```

- Birinchi ishga tushganda server `SADO_LANGS` tillarining modellarini yuklab oladi (standart: `uz,ru,en`,
  taxminan 75 MB).
- Keyingi ishga tushirishlar bir soniya oladi.
- Docker compose bilan ishlash uchun: `.env.example` faylini `.env` deb nusxalang, unga kalitni yozing va
  `docker compose up -d` ni ishga tushiring.

### Tillar

Standart tillar `uz`, `ru` va `en`. Boshqa tilni ikki yo'l bilan qo'shish mumkin:

```bash
# doimiy: server ishga tushganda yuklanadigan va avtomatik aniqlanadigan tillar
docker run ... -e SADO_LANGS=uz,ru,en,tr,kk ghcr.io/javohir-a/sado

# hoziroq, ishlab turgan serverga (keyin lang=de bilan darhol ishlatsa bo'ladi)
docker exec sado sado pull de
```

Barcha tillar: [docs/languages.md](docs/languages.md).

## Go'dan ishlatish

```bash
go get github.com/Javohir-A/sado
```

```go
c := sado.NewFromEnv() // SADO_URL, SADO_API_KEY

res, err := c.TranscribeFile(ctx, "ovoz.ogg")          // til o'zi aniqlanadi
res, err = c.TranscribeFile(ctx, "qongiroq.mp3", sado.Lang("uz"))
fmt.Println(res.Text)
os.WriteFile("video.srt", []byte(res.SRT()), 0o644)  // subtitr

// jonli ovoz: diktovka, qo'ng'iroq, uchrashuv
s, _ := c.Stream(ctx, sado.Lang("uz"))
go io.Copy(s, mikrofon)        // 16 kHz mono PCM16
for e := range s.Events() {    // "partial": hali tugamagan so'zlar, "sentence": tayyor gap
    fmt.Println(e.Type, e.Text)
}
matn, _ := s.Close()
```

Telegram ovozli xabarlari:

```go
tr := telegram.New(sado.NewFromEnv(), botToken)
res, err := tr.TranscribeMessage(ctx, update.Message)
```

## AI agentlar uchun

- **MCP.** Claude Code yoki boshqa MCP klienti Sado'ni tool sifatida ishlata oladi:
  ```bash
  go install github.com/Javohir-A/sado/cmd/sado-mcp@latest
  claude mcp add sado -e SADO_URL=http://localhost:7272 -e SADO_API_KEY=$KEY -- sado-mcp
  ```
- **Loyihaga ulash.** [CLAUDE.md](CLAUDE.md) agentga Sado'ni istalgan loyihaga qanday ulashni tushuntiradi.
  Agentingizga tayyor skill berish uchun [claude/skills/sado](claude/skills/sado/SKILL.md) papkasini loyihangizning
  `.claude/skills/` papkasiga nusxalang.

## Sozlamalar va xavfsizlik

Barcha sozlamalar [README.md](README.md#configuration) va [.env.example](.env.example) fayllarida.

Internetdan kirish mumkin bo'lgan serverda:
- `SADO_API_KEYS` ni albatta qo'ying.
- TLS'ni reverse proxy orqali qo'shing (Caddy, nginx).

## Litsenziya

- **Server (`server/`):** GPL-3.0-or-later, chunki u tinyasr asosida qurilgan.
  - Serverni o'zingiz xizmat sifatida ishlatsangiz, ilovalaringizga hech qanday majburiyat tushmaydi.
  - Server binarini yoki image'ini boshqalarga bersangiz, manba kodni ham berishingiz kerak. Manba kod shu repo.
- **Go SDK, Telegram helper, MCP va misollar:** MIT. Yopiq loyihalarda ham bemalol ishlatish mumkin.
- **Modellar:** tinyasr'niki, GPL.
  - O'zbek modeli [kotib.ai](https://kotib.ai/) bilan hamkorlikda o'qitilgan.

© 2026 Javohir Abdusamatov.
