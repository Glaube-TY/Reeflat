package main

import (
	"crypto/hmac"
	"crypto/pbkdf2"
	"crypto/rand"
	"crypto/sha256"
	"encoding/json"
	"fmt"
	"io"
	"net/http"
	"os"
	"strings"
	"sync"
	"time"
	"unicode/utf8"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

type webPassword struct {
	Format int    `json:"format"`
	Salt   []byte `json:"salt"`
	Hash   []byte `json:"hash"`
}

func writeWebPassword(input io.Reader, output io.Writer) error {
	source, err := io.ReadAll(io.LimitReader(input, 1027))
	password := strings.TrimSuffix(strings.TrimSuffix(string(source), "\n"), "\r")
	if err != nil || password == "" || len(password) > 1024 || !utf8.ValidString(password) || strings.ContainsAny(password, "\r\n\x00") {
		return fmt.Errorf("provide one nonempty password on standard input")
	}
	salt := make([]byte, 16)
	if _, err = rand.Read(salt); err != nil {
		return err
	}
	hash, err := pbkdf2.Key(sha256.New, password, salt, 600000, 32)
	if err != nil {
		return err
	}
	return json.NewEncoder(output).Encode(webPassword{Format: 1, Salt: salt, Hash: hash})
}

func readWebPassword(name string) (*webPassword, error) {
	if name == "" {
		return nil, nil
	}
	file, err := os.Open(name)
	if err != nil {
		return nil, fmt.Errorf("cannot read Web password configuration")
	}
	defer file.Close()
	info, err := file.Stat()
	if err != nil || !info.Mode().IsRegular() || info.Size() > 512 {
		return nil, fmt.Errorf("invalid Web password configuration")
	}
	source, err := io.ReadAll(io.LimitReader(file, 513))
	var password webPassword
	if err != nil || contract.Decode(source, &password) != nil || password.Format != 1 || len(password.Salt) != 16 || len(password.Hash) != 32 {
		return nil, fmt.Errorf("invalid Web password configuration")
	}
	return &password, nil
}

func webLogin(opts httpServerOptions) http.Handler {
	var mu sync.Mutex
	var window time.Time
	attempts := 0
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		w.Header().Set("Cache-Control", "no-store")
		w.Header().Set("X-Content-Type-Options", "nosniff")
		if r.Method != http.MethodPost {
			w.Header().Set("Allow", http.MethodPost)
			http.Error(w, "method not allowed", http.StatusMethodNotAllowed)
			return
		}
		scheme := "http"
		if r.TLS != nil {
			scheme = "https"
		}
		if origin := r.Header.Get("Origin"); origin != "" && origin != scheme+"://"+r.Host {
			http.Error(w, "forbidden", http.StatusForbidden)
			return
		}
		mu.Lock()
		if time.Since(window) >= time.Minute {
			window, attempts = time.Now(), 0
		}
		allowed := attempts < 8
		if allowed {
			attempts++
		}
		mu.Unlock()
		if !allowed {
			w.Header().Set("Retry-After", "60")
			http.Error(w, "too many attempts", http.StatusTooManyRequests)
			return
		}
		r.Body = http.MaxBytesReader(w, r.Body, 2048)
		source, err := io.ReadAll(r.Body)
		var input struct {
			Password string `json:"password"`
		}
		if err != nil || contract.Decode(source, &input) != nil || input.Password == "" || len(input.Password) > 1024 {
			http.Error(w, "invalid_argument", http.StatusBadRequest)
			return
		}
		accepted := opts.SessionToken != "" && hmac.Equal([]byte(input.Password), []byte(opts.SessionToken))
		if !accepted && opts.Password != nil {
			derived, err := pbkdf2.Key(sha256.New, input.Password, opts.Password.Salt, 600000, 32)
			accepted = err == nil && hmac.Equal(derived, opts.Password.Hash)
		}
		if !accepted || opts.SessionToken == "" {
			http.Error(w, "unauthorized", http.StatusUnauthorized)
			return
		}
		w.Header().Set("Content-Type", "application/json")
		_ = json.NewEncoder(w).Encode(map[string]string{"token": opts.SessionToken})
	})
}
