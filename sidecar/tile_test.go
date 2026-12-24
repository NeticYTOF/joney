package main

import (
	"image"
	"image/color"
	"image/png"
	"os"
	"path/filepath"
	"testing"
)

// writePNG puts a two-colour test image on disk and returns its path.
func writePNG(t *testing.T, w, h int) string {
	t.Helper()
	img := image.NewRGBA(image.Rect(0, 0, w, h))
	for x := 0; x < w; x++ {
		for y := 0; y < h; y++ {
			if x < w/2 {
				img.Set(x, y, color.RGBA{R: 255, A: 255})
			} else {
				img.Set(x, y, color.RGBA{B: 255, A: 255})
			}
		}
	}
	path := filepath.Join(t.TempDir(), "a.png")
	f, err := os.Create(path)
	if err != nil {
		t.Fatal(err)
	}
	if err := png.Encode(f, img); err != nil {
		t.Fatal(err)
	}
	if err := f.Close(); err != nil {
		t.Fatal(err)
	}
	return path
}

func TestDecodeTileFitsInsideTheBoxWithoutStretching(t *testing.T) {
	path := writePNG(t, 40, 20)
	rgb, w, h, err := decodeTile(path, 8, 4)
	if err != nil {
		t.Fatalf("decode: %v", err)
	}
	// The box is 8 cells by 4 cells, so 8 by 8 pixels. A 2:1 source fits as
	// 8 by 4: width wins, height follows the aspect ratio.
	if w != 8 || h != 4 {
		t.Fatalf("wanted 8x4 pixels, got %dx%d", w, h)
	}
	if len(rgb) != w*h*3 {
		t.Fatalf("wanted %d bytes, got %d", w*h*3, len(rgb))
	}
	// Left half red, right half blue, sampled from the source.
	left := rgb[0:3]
	right := rgb[((w-1)*3):((w-1)*3 + 3)]
	if left[0] != 255 || left[1] != 0 || left[2] != 0 {
		t.Fatalf("left pixel should be red, got %v", left)
	}
	if right[0] != 0 || right[2] != 255 {
		t.Fatalf("right pixel should be blue, got %v", right)
	}
}

func TestDecodeTileRefusesAFileThatIsNotAnImage(t *testing.T) {
	path := filepath.Join(t.TempDir(), "not-an-image.txt")
	if err := os.WriteFile(path, []byte("hello"), 0o600); err != nil {
		t.Fatal(err)
	}
	if _, _, _, err := decodeTile(path, 8, 4); err == nil {
		t.Fatal("a text file is not an image and must not decode")
	}
}

func TestDecodeTileNeedsAPositiveSize(t *testing.T) {
	path := writePNG(t, 4, 4)
	if _, _, _, err := decodeTile(path, 0, 4); err == nil {
		t.Fatal("a zero-width tile is not a tile")
	}
}
