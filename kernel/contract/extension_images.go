package contract

import (
	"bytes"
	"encoding/binary"
	"image/jpeg"
	"image/png"
)

func validDisplayImage(body []byte, extension string, cover bool) bool {
	validSize := func(width, height int) bool {
		if cover {
			return width == height && width >= 128 && width <= 512
		}
		return width > 0 && height > 0 && width <= 2048 && height <= 2048 && width*height <= 3000000
	}
	switch extension {
	case ".png":
		config, err := png.DecodeConfig(bytes.NewReader(body))
		if err != nil || !validSize(config.Width, config.Height) {
			return false
		}
		for offset := 8; offset+12 <= len(body); {
			length := int(binary.BigEndian.Uint32(body[offset:]))
			if length < 0 || length > len(body)-offset-12 {
				return false
			}
			kind := string(body[offset+4 : offset+8])
			if kind == "acTL" || kind == "fcTL" || kind == "fdAT" {
				return false
			}
			offset += 12 + length
			if kind == "IEND" {
				if offset != len(body) {
					return false
				}
				_, err = png.Decode(bytes.NewReader(body))
				return err == nil
			}
		}
	case ".jpg", ".jpeg":
		config, err := jpeg.DecodeConfig(bytes.NewReader(body))
		if err != nil || !validSize(config.Width, config.Height) || !jpegMetadataSafe(body) {
			return false
		}
		_, err = jpeg.Decode(bytes.NewReader(body))
		return err == nil
	case ".webp":
		return validSize(webpSize(body))
	}
	return false
}

func jpegMetadataSafe(body []byte) bool {
	for offset := 2; offset < len(body); {
		if body[offset] != 0xff {
			offset++
			continue
		}
		offset++
		for offset < len(body) && body[offset] == 0xff {
			offset++
		}
		if offset >= len(body) {
			return false
		}
		marker := body[offset]
		offset++
		if marker == 0xd9 {
			return offset == len(body)
		}
		if marker == 0 || marker >= 0xd0 && marker <= 0xd7 {
			continue
		}
		if offset+2 > len(body) {
			return false
		}
		size := int(binary.BigEndian.Uint16(body[offset:]))
		if size < 2 || size > len(body)-offset {
			return false
		}
		segment := body[offset+2 : offset+size]
		if marker == 0xe1 && bytes.HasPrefix(segment, []byte("Exif")) && !safeExif(segment) {
			return false
		}
		offset += size
	}
	return false
}

func safeExif(body []byte) bool {
	body = bytes.TrimPrefix(body, []byte("Exif\x00\x00"))
	if len(body) < 8 {
		return false
	}
	var order binary.ByteOrder
	switch string(body[:2]) {
	case "II":
		order = binary.LittleEndian
	case "MM":
		order = binary.BigEndian
	default:
		return false
	}
	if order.Uint16(body[2:]) != 42 {
		return false
	}
	offset := int(order.Uint32(body[4:]))
	if offset < 8 || offset > len(body)-2 {
		return false
	}
	count := int(order.Uint16(body[offset:]))
	offset += 2
	if count > (len(body)-offset)/12 {
		return false
	}
	for range count {
		if order.Uint16(body[offset:]) == 0x8825 {
			return false
		}
		offset += 12
	}
	return true
}

func webpSize(body []byte) (int, int) {
	if len(body) < 20 || string(body[:4]) != "RIFF" || string(body[8:12]) != "WEBP" || binary.LittleEndian.Uint32(body[4:]) != uint32(len(body)-8) {
		return 0, 0
	}
	var width, height, canvasWidth, canvasHeight int
	for offset := 12; offset < len(body); {
		if len(body)-offset < 8 {
			return 0, 0
		}
		kind := string(body[offset : offset+4])
		length := int(binary.LittleEndian.Uint32(body[offset+4:]))
		offset += 8
		if length < 0 || length > len(body)-offset {
			return 0, 0
		}
		chunk := body[offset : offset+length]
		offset += length + length%2
		if offset > len(body) {
			return 0, 0
		}
		switch kind {
		case "ANIM", "ANMF":
			return 0, 0
		case "EXIF":
			if !safeExif(chunk) {
				return 0, 0
			}
		case "VP8X":
			if length != 10 || offset != 30 || chunk[0]&2 != 0 {
				return 0, 0
			}
			canvasWidth = 1 + int(binary.LittleEndian.Uint32(chunk[4:])&0xffffff)
			canvasHeight = 1 + int(binary.LittleEndian.Uint32(chunk[6:])>>8)
		case "VP8 ":
			if width != 0 || length <= 10 || chunk[0]&1 != 0 || string(chunk[3:6]) != "\x9d\x01\x2a" || int(binary.LittleEndian.Uint32(chunk[:4])&0xffffff)>>5 > length-10 {
				return 0, 0
			}
			width = int(binary.LittleEndian.Uint16(chunk[6:]) & 0x3fff)
			height = int(binary.LittleEndian.Uint16(chunk[8:]) & 0x3fff)
		case "VP8L":
			if width != 0 || length <= 5 || chunk[0] != 0x2f || chunk[4]&0xe0 != 0 {
				return 0, 0
			}
			bits := binary.LittleEndian.Uint32(chunk[1:])
			width = 1 + int(bits&0x3fff)
			height = 1 + int((bits>>14)&0x3fff)
		}
	}
	if canvasWidth != 0 && (width != canvasWidth || height != canvasHeight) {
		return 0, 0
	}
	return width, height
}
