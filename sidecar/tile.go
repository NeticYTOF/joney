package main

import (
	"errors"
	"image"
	_ "image/gif"
	_ "image/jpeg"
	_ "image/png"
	"os"
)

// decodeTile reads an image file and shrinks it to a grid small enough to draw
// in a terminal: at most cols cells wide and rows cells tall, which is cols by
// rows*2 pixels because a terminal cell is two pixels high.
//
// Nearest neighbour on purpose. A thumbnail here exists so a person recognises
// the picture in a chat list, not so it can be printed, and at 80x24 a box filter
// costs more than it shows. The full-resolution image is never held: the grid is
// the only thing that leaves this function.
func decodeTile(path string, cols, rows int) (rgb []uint8, width, height int, err error) {
	if cols <= 0 || rows <= 0 {
		return nil, 0, 0, errors.New("a tile needs a positive size")
	}
	f, err := os.Open(path)
	if err != nil {
		return nil, 0, 0, err
	}
	defer f.Close()
	src, _, err := image.Decode(f)
	if err != nil {
		return nil, 0, 0, err
	}
	b := src.Bounds()
	sw, sh := b.Dx(), b.Dy()
	if sw <= 0 || sh <= 0 {
		return nil, 0, 0, errors.New("that image has no pixels")
	}

	maxW, maxH := cols, rows*2
	// Keep the aspect ratio: fit inside the box, never stretch.
	w, h := maxW, maxH
	if sw*maxH > sh*maxW {
		h = sh * maxW / sw
	} else {
		w = sw * maxH / sh
	}
	if w < 1 {
		w = 1
	}
	if h < 1 {
		h = 1
	}

	rgb = make([]uint8, w*h*3)
	for y := 0; y < h; y++ {
		sy := b.Min.Y + y*sh/h
		for x := 0; x < w; x++ {
			sx := b.Min.X + x*sw/w
			r, g, bl, _ := src.At(sx, sy).RGBA()
			i := (y*w + x) * 3
			// RGBA() returns 16-bit values; the high byte is the 8-bit channel.
			rgb[i] = uint8(r >> 8)
			rgb[i+1] = uint8(g >> 8)
			rgb[i+2] = uint8(bl >> 8)
		}
	}
	return rgb, w, h, nil
}
