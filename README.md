# penpot-figma-tools

Workspace Rust z dwoma programami: **penpot2fig** (konwerter) i **openpencil-rs** (mały CLI do plików `.fig`, patrz niżej).

## penpot2fig

Konwerter plików **Penpot** (`.penpot`) do **Figma** (`.fig`), napisany w Rust. Działa w CLI, bez zależności od Penpota ani Figmy.

```sh
cargo build --release
./target/release/penpot2fig Design.penpot -o Design.fig
```

`-o` jest opcjonalne (domyślnie nazwa wejścia z rozszerzeniem `.fig`). Wejściem może być też rozpakowany katalog eksportu.

## Jak to działa

- Wczytuje eksport Penpota (zip: `files/<id>/pages/<page>/<shape>.json`).
- Mapuje drzewo kształtów na rekordy `NodeChange` Figmy i serializuje je do formatu Kiwi na podstawie binarnego schematu Figmy (`assets/figma.kiwi`), z kontenerem `fig-kiwi` w zipie.
- Strony -> strony (CANVAS), boardy i frame -> FRAME, grupy -> GROUP, `rect`/`circle`/`path`/`text`/`bool` -> RECTANGLE/ELLIPSE/VECTOR/TEXT/BOOLEAN_OPERATION.

Obsługiwane: wypełnienia (kolor, gradient liniowy/radialny), obrysy (grubość, wyrównanie, końcówki, przerywane, grubości per strona), cienie (drop/inner), blur, promienie narożników, krycie, tryby mieszania, ograniczenia, obrót/odbicie (przez macierze), maski, auto-layout flex (kierunek, odstępy, paddingi, justify/align, rozciąganie dzieci, wrap), teksty z wieloma stylami (font, waga, rozmiar, kolor, interlinia, odstępy, dekoracje, wielkość liter).

Nieobsługiwane (z ostrzeżeniem na stderr): wypełnienia obrazem (szary placeholder), grid layout (pozycje zostają, bez auto-layoutu), `svg-raw`, komponenty (importowane jako zwykłe frame'y).

## Uwagi

- Penpot trzyma dzieci layoutu flex `row`/`column` w odwrotnej kolejności - konwerter to odwraca.
- Fonty nie są osadzane (jak w Figmie): render zależy od zainstalowanych fontów.

## openpencil-rs

CLI w Rust do plików `.fig` (bez MCP): podgląd, analiza, **edycja poleceniami** i **eksport do PNG/JPG**. Id węzłów mają postać `1:10424` (patrz `tree` / `find`). Komendy edycji zapisują do tego samego pliku, chyba że podasz `-o`.

```sh
# podgląd
openpencil-rs info Design.fig
openpencil-rs pages Design.fig
openpencil-rs tree Design.fig --page HTTP --depth 1
openpencil-rs find Design.fig --text "Wyślij" --type TEXT      # też --name, --page, --json
openpencil-rs node Design.fig 1:2498                           # wszystkie właściwości węzła

# analiza
openpencil-rs fonts Design.fig                                 # użyte fonty i czy są zainstalowane
openpencil-rs analyze Design.fig [--css]                       # kolory, fonty, rozmiary, promienie
openpencil-rs lint Design.fig [--strict]                       # np. pusty tekst, brakujący font, mały tekst
openpencil-rs diff stary.fig nowy.fig                          # różnice (dopasowanie po ścieżce nazw)

# edycja
openpencil-rs set Design.fig 1:2498 text="Send" textColor="#ffee00" fontSize=16 x=10 opacity=0.8
openpencil-rs create Design.fig --parent 1:10424 --type RECTANGLE --name Badge --x 900 --y 300 --width 120 --height 60 --fill "#ff3366" --radius 12
openpencil-rs create Design.fig --parent 1:10424 --type TEXT --text "Hej" --x 10 --y 10
openpencil-rs clone  Design.fig 1:10424 --dx 1400
openpencil-rs move   Design.fig 1:5 --to 1:10424 --index 0
openpencil-rs delete Design.fig 1:5 1:6
openpencil-rs page-add|page-rename|page-delete ...
openpencil-rs split Design.fig --page Ustawienia --by ciemny,jasny -o Ustawienia.fig

# eksport
openpencil-rs export Design.fig --node 1:10424 -s 2 -o ramka.png
openpencil-rs export Design.fig --node 1:10424 -q 85 -o ramka.jpg    # też --background "#ffffff"
openpencil-rs export Design.fig --page "Neruvik IDE" -o strona.png
openpencil-rs export-all Design.fig --page HTTP -f jpg --output-dir out/   # każda ramka najwyższego poziomu do osobnego pliku
```

Właściwości dla `set`: `name, visible, opacity, x, y, width, height, rotation, fill, stroke, strokeWeight, cornerRadius, clip, text, fontSize, fontFamily, fontWeight, textColor, lineHeight, letterSpacing, textAlign, constraintH, constraintV`. `x`/`y` są względem rodzica. Kolory: `#rrggbb` lub `#rrggbbaa`, kilka wypełnień łączysz `+`, `none` usuwa.

Render (tiny-skia): prostokąty z promieniami, elipsy, wektory, gradienty (liniowe/radialne), obrazy (z archiwum `.fig`), obrysy (także wewnętrzne/zewnętrzne, przerywane, per strona), cienie zewnętrzne i wewnętrzne, blur warstwy i tła, operacje boolowskie, przycinanie ramek, krycie, tekst z fontów systemowych (wiele stylów, zawijanie, wyrównanie). Nie ma: SVG/PDF/HTML/JSX, wariantów/komponentów i zmiennych, MCP.

## Wydania (Linux)

Wydanie buduje workflow `.github/workflows/release.yml`:

```sh
git tag v0.1.0 && git push origin v0.1.0
```

Po kilku minutach w *Releases* pojawi się archiwum `penpot-figma-tools-v0.1.0-linux-x86_64.tar.gz` (z sumą SHA-256) oraz osobne binarki `penpot2fig-...` i `openpencil-rs-...`. Po pobraniu: `chmod +x penpot2fig-* && ./penpot2fig-* Design.penpot -o Design.fig`.

## Weryfikacja

Wynik renderowano przez `@open-pencil/cli` (`openpencil export out.fig --node <id> -f png`), zrzuty w `docs/screenshots/`. Porównanie z eksportem z Penpota: `porownanie_ref_fig_diff.png` (referencja | Figma | różnica) - różnią się praktycznie tylko glify tekstu Roboto Mono (brak fontu w środowisku renderu, ok. 2% pikseli).
