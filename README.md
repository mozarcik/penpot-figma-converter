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

Minimalny odpowiednik CLI OpenPencil napisany w Rust (nie jest to pełny port edytora - tylko wycinek):

```sh
openpencil-rs info Design.fig                       # strony, liczba węzłów, fonty
openpencil-rs pages Design.fig
openpencil-rs tree Design.fig --page HTTP --depth 1
openpencil-rs split Design.fig --page Ustawienia --by ciemny,jasny -o Ustawienia.fig
openpencil-rs export Design.fig --node 1:10424 -s 2 -o ramka.png
openpencil-rs export Design.fig --page "Neruvik IDE" -o strona.png
```

`split` tworzy po jednej nowej stronie na każdy sufiks nazwy ramki (`Ustawienia – ciemny`, `Ustawienia – jasny`). Render PNG (tiny-skia) obsługuje prostokąty, elipsy, wektory, gradienty, obrysy, cienie, przycinanie ramek i tekst (fonty systemowe). Nie obsługuje obrazów, blura, wewnętrznych cieni ani operacji boolowskich.

## Wydania (Linux)

Wydanie buduje workflow `.github/workflows/release.yml`:

```sh
git tag v0.1.0 && git push origin v0.1.0
```

Po kilku minutach w *Releases* pojawi się archiwum `penpot-figma-tools-v0.1.0-linux-x86_64.tar.gz` (z sumą SHA-256) oraz osobne binarki `penpot2fig-...` i `openpencil-rs-...`. Po pobraniu: `chmod +x penpot2fig-* && ./penpot2fig-* Design.penpot -o Design.fig`.

## Weryfikacja

Wynik renderowano przez `@open-pencil/cli` (`openpencil export out.fig --node <id> -f png`), zrzuty w `docs/screenshots/`. Porównanie z eksportem z Penpota: `porownanie_ref_fig_diff.png` (referencja | Figma | różnica) - różnią się praktycznie tylko glify tekstu Roboto Mono (brak fontu w środowisku renderu, ok. 2% pikseli).
