package s3relay

import (
	"context"
	"crypto/hmac"
	"crypto/sha256"
	"encoding/hex"
	"encoding/xml"
	"errors"
	"fmt"
	"io"
	"net"
	"net/http"
	"net/url"
	"path"
	"slices"
	"strings"
	"time"
)

const MaxObjectBytes = 64<<20 + 8192
const emptyHash = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"

var (
	ErrConfig    = errors.New("invalid_relay_configuration")
	ErrRemote    = errors.New("relay_object_store_unavailable")
	ErrMissing   = errors.New("relay_object_missing")
	ErrIntegrity = errors.New("relay_object_integrity")
	ErrOccupied  = errors.New("relay_prefix_occupied")
)

type Location struct {
	Endpoint      string `json:"endpoint"`
	Region        string `json:"region"`
	Bucket        string `json:"bucket"`
	Prefix        string `json:"prefix"`
	VirtualHosted bool   `json:"virtualHosted"`
}

type Credentials struct {
	AccessKeyID     string `json:"accessKeyId"`
	SecretAccessKey string `json:"secretAccessKey"`
	SessionToken    string `json:"sessionToken,omitempty"`
}

type Client struct {
	http      *http.Client
	location  Location
	bucketURL url.URL
	keys      Credentials
	now       func() time.Time
	gate      func(context.Context) error
}

func safePath(value string) bool {
	if value == "" || path.Clean(value) != value || strings.HasPrefix(value, "/") || len(value) > 1023 {
		return false
	}
	for _, part := range strings.Split(value, "/") {
		if part == "." || part == ".." || strings.TrimSpace(part) == "" {
			return false
		}
	}
	return !strings.ContainsAny(value, "\\\x00\r\n\t")
}

func token(value string, limit int, alphabet string) bool {
	return len(value) != 0 && len(value) <= limit &&
		!strings.ContainsFunc(value, func(char rune) bool { return !strings.ContainsRune(alphabet, char) })
}

func safeCredential(value string, limit int) bool {
	return len(value) <= limit && !strings.ContainsFunc(value, func(char rune) bool { return char <= ' ' || char > '~' })
}

func NewClient(location Location, keys Credentials, gate func(context.Context) error) (*Client, error) {
	endpoint, err := url.Parse(location.Endpoint)
	if err != nil || endpoint.Hostname() == "" || endpoint.User != nil || endpoint.Fragment != "" ||
		endpoint.RawQuery != "" || endpoint.ForceQuery || endpoint.Opaque != "" || len(location.Endpoint) > 512 {
		return nil, ErrConfig
	}
	ip := net.ParseIP(endpoint.Hostname())
	if endpoint.Scheme != "https" && (endpoint.Scheme != "http" || ip == nil || !ip.IsLoopback() || location.VirtualHosted) {
		return nil, ErrConfig
	}
	const letters = "abcdefghijklmnopqrstuvwxyz0123456789"
	if !token(location.Region, 64, letters+"-") || !token(location.Bucket, 63, letters+".-") ||
		len(location.Bucket) < 3 || strings.Contains(location.Bucket, "..") ||
		!token(location.Bucket[:1], 1, letters) || !token(location.Bucket[len(location.Bucket)-1:], 1, letters) ||
		!safePath(location.Prefix) || len(location.Prefix) > 768 ||
		!token(keys.AccessKeyID, 128, letters+strings.ToUpper(letters)+"-_.") ||
		keys.SecretAccessKey == "" || !safeCredential(keys.SecretAccessKey, 256) || !safeCredential(keys.SessionToken, 8192) {
		return nil, ErrConfig
	}
	base := strings.TrimSuffix(endpoint.Path, "/")
	if base != "" && !safePath(strings.TrimPrefix(base, "/")) {
		return nil, ErrConfig
	}
	if location.VirtualHosted {
		if ip != nil {
			return nil, ErrConfig
		}
		endpoint.Host = location.Bucket + "." + endpoint.Host
	} else {
		base += "/" + location.Bucket
	}
	endpoint.Path, endpoint.RawPath = base+"/", ""
	return &Client{
		http: &http.Client{
			Transport: &http.Transport{
				ForceAttemptHTTP2: true, MaxIdleConnsPerHost: 2, IdleConnTimeout: 30 * time.Second,
				DialContext:         (&net.Dialer{Timeout: 8 * time.Second}).DialContext,
				TLSHandshakeTimeout: 8 * time.Second, ResponseHeaderTimeout: 20 * time.Second, DisableCompression: true,
			},
			Timeout:       2 * time.Minute,
			CheckRedirect: func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse },
		},
		location: location, keys: keys, bucketURL: *endpoint, now: time.Now, gate: gate,
	}, nil
}

func hmac256(key, message []byte) []byte {
	digest := hmac.New(sha256.New, key)
	digest.Write(message)
	return digest.Sum(nil)
}

func encodeQuery(values url.Values) string {
	encoded := make([]string, 0, len(values))
	for name, entries := range values {
		for _, value := range entries {
			encoded = append(encoded, uriEncode(name, false)+"="+uriEncode(value, false))
		}
	}
	slices.Sort(encoded)
	return strings.Join(encoded, "&")
}

func uriEncode(value string, slash bool) string {
	const digits = "0123456789ABCDEF"
	var escaped strings.Builder
	for index := range len(value) {
		char := value[index]
		switch {
		case char >= 'A' && char <= 'Z', char >= 'a' && char <= 'z', char >= '0' && char <= '9',
			char == '-' || char == '_' || char == '.' || char == '~', slash && char == '/':
			escaped.WriteByte(char)
		default:
			escaped.WriteByte('%')
			escaped.WriteByte(digits[char>>4])
			escaped.WriteByte(digits[char&15])
		}
	}
	return escaped.String()
}

func sign(request *http.Request, keys Credentials, region, digest string, now time.Time) {
	stamp := now.UTC().Format("20060102T150405Z")
	request.Header.Set("x-amz-date", stamp)
	request.Header.Set("x-amz-content-sha256", digest)
	if keys.SessionToken != "" {
		request.Header.Set("x-amz-security-token", keys.SessionToken)
	}
	names := []string{"host", "x-amz-content-sha256", "x-amz-date"}
	if keys.SessionToken != "" {
		names = append(names, "x-amz-security-token")
	}
	if request.Header.Get("If-None-Match") != "" {
		names = append(names, "if-none-match")
	}
	if request.Header.Get("Range") != "" {
		names = append(names, "range")
	}
	if request.Header.Get(sealedHashHeader) != "" {
		names = append(names, sealedHashHeader)
	}
	slices.Sort(names)
	var headers strings.Builder
	for _, name := range names {
		value := request.Header.Get(name)
		if name == "host" {
			value = request.URL.Host
		}
		headers.WriteString(name + ":" + strings.Join(strings.Fields(value), " ") + "\n")
	}
	signed := strings.Join(names, ";")
	canonical := strings.Join([]string{request.Method, uriEncode(request.URL.Path, true), request.URL.RawQuery, headers.String(), signed, digest}, "\n")
	requestHash := sha256.Sum256([]byte(canonical))
	scope := stamp[:8] + "/" + region + "/s3/aws4_request"
	toSign := "AWS4-HMAC-SHA256\n" + stamp + "\n" + scope + "\n" + hex.EncodeToString(requestHash[:])
	key := hmac256([]byte("AWS4"+keys.SecretAccessKey), []byte(stamp[:8]))
	for _, part := range []string{region, "s3", "aws4_request"} {
		key = hmac256(key, []byte(part))
	}
	signature := hex.EncodeToString(hmac256(key, []byte(toSign)))
	request.Header.Set("Authorization", "AWS4-HMAC-SHA256 Credential="+keys.AccessKeyID+"/"+scope+", SignedHeaders="+signed+", Signature="+signature)
}

func (client *Client) Close() { client.http.CloseIdleConnections() }

func (client *Client) request(ctx context.Context, method, key string, query url.Values, source io.Reader, length int64, digest string, createOnly bool) (*http.Response, error) {
	if client.gate != nil {
		if err := client.gate(ctx); err != nil {
			return nil, err
		}
	}
	target := client.bucketURL
	if key != "" {
		if !safePath(key) || len(client.location.Prefix)+1+len(key) > 1024 {
			return nil, ErrConfig
		}
		target.Path += client.location.Prefix + "/" + key
	}
	target.RawPath = uriEncode(target.Path, true)
	target.RawQuery = encodeQuery(query)
	if source != nil {
		source = io.NopCloser(source)
	}
	request, err := http.NewRequestWithContext(ctx, method, target.String(), source)
	if err != nil {
		return nil, ErrConfig
	}
	request.ContentLength = length
	if method == http.MethodPut {
		request.Header.Set(sealedHashHeader, digest)
		if createOnly {
			request.Header.Set("If-None-Match", "*")
		}
	}
	sign(request, client.keys, client.location.Region, digest, client.now())
	response, err := client.http.Do(request)
	if err != nil {
		return nil, errors.Join(ErrRemote, ctx.Err())
	}
	if response.StatusCode >= 200 && response.StatusCode < 300 && response.ContentLength <= MaxObjectBytes {
		return response, nil
	}
	response.Body.Close()
	if response.StatusCode == http.StatusNotFound {
		return nil, ErrMissing
	}
	return nil, fmt.Errorf("%w: HTTP %d", ErrRemote, response.StatusCode)
}

func (client *Client) HeadObject(ctx context.Context, key string) (int64, error) {
	size, _, err := client.head(ctx, key)
	return size, err
}

func (client *Client) head(ctx context.Context, key string) (int64, string, error) {
	if key == "" {
		return 0, "", ErrConfig
	}
	response, err := client.request(ctx, http.MethodHead, key, nil, nil, 0, emptyHash, false)
	if err != nil {
		return 0, "", err
	}
	defer response.Body.Close()
	if response.ContentLength < 0 {
		return 0, "", ErrIntegrity
	}
	return response.ContentLength, response.Header.Get(sealedHashHeader), nil
}

type objectProgressKey struct{}

func WithObjectProgress(ctx context.Context, progress func(int)) context.Context {
	return context.WithValue(ctx, objectProgressKey{}, progress)
}

type boundedObject struct {
	progress func(int)
	*io.LimitedReader
	io.Closer
}

func (body boundedObject) Read(target []byte) (int, error) {
	size, err := body.LimitedReader.Read(target)
	if body.LimitedReader.N == 0 {
		return size, ErrIntegrity
	}
	if size > 0 && body.progress != nil {
		body.progress(size)
	}
	return size, err
}

func (client *Client) GetObject(ctx context.Context, key string) (io.ReadCloser, error) {
	if key == "" {
		return nil, ErrConfig
	}
	response, err := client.request(ctx, http.MethodGet, key, nil, nil, 0, emptyHash, false)
	if err != nil {
		return nil, err
	}
	progress, _ := ctx.Value(objectProgressKey{}).(func(int))
	return boundedObject{progress, &io.LimitedReader{R: response.Body, N: MaxObjectBytes + 1}, response.Body}, nil
}

func (client *Client) PutObject(ctx context.Context, key string, source io.Reader, length int64, digest string) error {
	return client.put(ctx, key, source, length, digest, false)
}

func (client *Client) put(ctx context.Context, key string, source io.Reader, length int64, digest string, createOnly bool) error {
	if key == "" || source == nil || length <= 0 || length > MaxObjectBytes || !token(digest, 64, "0123456789abcdef") || len(digest) != 64 {
		return ErrConfig
	}
	response, err := client.request(ctx, http.MethodPut, key, nil, source, length, digest, createOnly)
	if err != nil {
		return err
	}
	return response.Body.Close()
}

func (client *Client) DeleteObject(ctx context.Context, key string, approved func(string) bool) error {
	if key == "" || approved == nil || !approved(key) {
		return ErrConfig
	}
	response, err := client.request(ctx, http.MethodDelete, key, nil, nil, 0, emptyHash, false)
	if err != nil {
		return err
	}
	return response.Body.Close()
}

func (client *Client) ListObjectsV2(ctx context.Context, folder string, visit func(string) error) error {
	if folder != "" && !safePath(folder) {
		return ErrConfig
	}
	ctx, cancel := context.WithTimeout(ctx, 2*time.Minute)
	defer cancel()
	locked := client.location.Prefix + "/"
	prefix := locked
	if folder != "" {
		prefix += folder + "/"
	}
	query := url.Values{"list-type": {"2"}, "prefix": {prefix}, "max-keys": {"1000"}, "encoding-type": {"url"}}
	seen := map[string]bool{}
	for {
		response, err := client.request(ctx, http.MethodGet, "", query, nil, 0, emptyHash, false)
		if err != nil {
			return err
		}
		var page struct {
			XMLName   xml.Name `xml:"ListBucketResult"`
			Encoding  string   `xml:"EncodingType"`
			Truncated bool     `xml:"IsTruncated"`
			Token     string   `xml:"NextContinuationToken"`
			Keys      []string `xml:"Contents>Key"`
		}
		const maxListBytes = 4 << 20
		raw, err := io.ReadAll(io.LimitReader(response.Body, maxListBytes+1))
		response.Body.Close()
		if err != nil || len(raw) > maxListBytes || xml.Unmarshal(raw, &page) != nil ||
			len(page.Keys) > 1000 || (page.Encoding != "" && page.Encoding != "url") {
			return ErrIntegrity
		}
		for _, key := range page.Keys {
			if page.Encoding == "url" {
				key, err = url.PathUnescape(key)
			}
			relative := strings.TrimPrefix(key, locked)
			if err != nil || !strings.HasPrefix(key, prefix) || !safePath(relative) || len(key) > 1024 {
				return ErrIntegrity
			}
			if err := visit(relative); err != nil {
				return err
			}
		}
		if !page.Truncated {
			return nil
		}
		if len(page.Token) == 0 || len(page.Token) > 8192 || seen[page.Token] {
			return ErrIntegrity
		}
		seen[page.Token] = true
		query.Set("continuation-token", page.Token)
	}
}
