package agent

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"io"
	"math/rand/v2"
	"net/http"
	"strconv"
	"strings"
	"sync"
	"time"

	openaimodel "github.com/cloudwego/eino-ext/components/model/openai"
	openaiapi "github.com/meguminnnnnnnnn/go-openai"
)

var (
	modelFirstResponseTimeout = errors.New("model_first_response_timeout")
	modelStreamIdle           = errors.New("model_stream_idle")
	modelRequestTimeout       = errors.New("model_request_timeout")
	modelStreamInterrupted    = errors.New("model_stream_interrupted")
	modelInvalidResponse      = errors.New("model_invalid_response")
	modelOutputIncomplete     = errors.New("model_output_incomplete")
	modelRateLimited          = errors.New("model_rate_limited")
	modelProviderFailed       = errors.New("model_provider_failed")
	modelAuthorizationFailed  = errors.New("model_authorization_failed")
	modelConnectionFailed     = errors.New("model_connection_failed")
	modelStreamingUnsupported = errors.New("model_streaming_unsupported")
)

type modelProgressKey struct{}

type ModelProgress struct {
	Requests      int   `json:"requests"`
	RequestedAtMS int64 `json:"requestedAtMs"`
	LastEventAtMS int64 `json:"lastEventAtMs,omitempty"`
}

type modelProgress struct {
	mutex sync.Mutex
	value ModelProgress
}

func (progress *modelProgress) start() {
	progress.mutex.Lock()
	defer progress.mutex.Unlock()
	progress.value = ModelProgress{Requests: progress.value.Requests + 1, RequestedAtMS: time.Now().UnixMilli()}
}

func (progress *modelProgress) received() {
	progress.mutex.Lock()
	defer progress.mutex.Unlock()
	progress.value.LastEventAtMS = time.Now().UnixMilli()
}

func (progress *modelProgress) snapshot() *ModelProgress {
	progress.mutex.Lock()
	defer progress.mutex.Unlock()
	if progress.value.Requests == 0 {
		return nil
	}
	value := progress.value
	return &value
}

type modelTransport struct {
	transport http.RoundTripper
	first     time.Duration
	idle      time.Duration
	total     time.Duration
}

type modelResponseClock struct {
	mutex    sync.Mutex
	timer    *time.Timer
	deadline time.Time
	idle     time.Duration
	cancel   context.CancelCauseFunc
	first    bool
	stopped  bool
}

func (clock *modelResponseClock) expire() {
	clock.mutex.Lock()
	defer clock.mutex.Unlock()
	if clock.stopped {
		return
	}
	if remaining := time.Until(clock.deadline); remaining > 0 {
		clock.timer.Reset(remaining)
		return
	}
	clock.stopped = true
	if clock.first {
		clock.cancel(modelFirstResponseTimeout)
	} else {
		clock.cancel(modelStreamIdle)
	}
}

func (clock *modelResponseClock) received() {
	clock.mutex.Lock()
	defer clock.mutex.Unlock()
	if clock.stopped {
		return
	}
	clock.first = false
	clock.deadline = time.Now().Add(clock.idle)
	clock.timer.Reset(clock.idle)
}

func (clock *modelResponseClock) stop() {
	clock.mutex.Lock()
	defer clock.mutex.Unlock()
	clock.stopped = true
	clock.timer.Stop()
}

type modelRetryAfter struct {
	delay time.Duration
}

func (failure *modelRetryAfter) Error() string { return modelRateLimited.Error() }

func (failure *modelRetryAfter) Unwrap() error { return modelRateLimited }

func retryAfter(value string, now time.Time) time.Duration {
	if seconds, err := strconv.ParseInt(strings.TrimSpace(value), 10, 64); err == nil {
		return time.Duration(min(60, max(0, seconds))) * time.Second
	}
	if when, err := http.ParseTime(value); err == nil {
		return min(time.Minute, max(0, when.Sub(now)))
	}
	return -1
}

func (transport modelTransport) RoundTrip(request *http.Request) (*http.Response, error) {
	progress, _ := request.Context().Value(modelProgressKey{}).(*modelProgress)
	if progress != nil {
		progress.start()
	}
	requestedStream := strings.Contains(strings.ToLower(request.Header.Get("Accept")), "text/event-stream")
	ctx := request.Context()
	var clock *modelResponseClock
	var stop func()
	if requestedStream {
		streamContext, cancel := context.WithCancelCause(ctx)
		ctx = streamContext
		first := max(transport.first, transport.idle)
		clock = &modelResponseClock{deadline: time.Now().Add(first), idle: transport.idle, cancel: cancel, first: true}
		clock.mutex.Lock()
		clock.timer = time.AfterFunc(first, clock.expire)
		clock.mutex.Unlock()
		stop = func() {
			clock.stop()
			cancel(nil)
		}
	} else {
		ctx, stop = context.WithTimeoutCause(ctx, transport.total, modelRequestTimeout)
	}
	response, err := transport.transport.RoundTrip(request.WithContext(ctx))
	if err != nil {
		cause := context.Cause(ctx)
		stop()
		if cause != nil {
			return nil, cause
		}
		return nil, modelConnectionFailed
	}
	if response.StatusCode == http.StatusTooManyRequests {
		response.Body.Close()
		stop()
		return nil, &modelRetryAfter{delay: retryAfter(response.Header.Get("Retry-After"), time.Now())}
	}
	contentType := strings.ToLower(response.Header.Get("Content-Type"))
	streaming := requestedStream && response.StatusCode == http.StatusOK
	if streaming && strings.HasPrefix(contentType, "application/json") {
		response.Body.Close()
		stop()
		return nil, modelStreamingUnsupported
	}
	response.Body = &modelResponseBody{
		ReadCloser: response.Body, ctx: ctx, stop: stop, clock: clock, progress: progress, streaming: streaming,
		chatCompletions: strings.HasSuffix(request.URL.Path, "/chat/completions"),
	}
	return response, nil
}

type modelResponseBody struct {
	io.ReadCloser
	ctx             context.Context
	stop            func()
	clock           *modelResponseClock
	progress        *modelProgress
	streaming       bool
	chatCompletions bool
	terminal        bool
	pendingTool     bool
	frame           []byte
	pendingError    error
}

func (body *modelResponseBody) Close() error {
	body.stop()
	return body.ReadCloser.Close()
}

func (body *modelResponseBody) Read(buffer []byte) (int, error) {
	if body.pendingError != nil {
		return 0, body.pendingError
	}
	size, err := body.ReadCloser.Read(buffer)
	if body.streaming {
		if accepted, frameErr := body.observeFrames(buffer[:size]); frameErr != nil {
			body.pendingError = frameErr
			body.clock.stop()
			return accepted, frameErr
		}
	} else if size > 0 {
		body.recordProgress()
	}
	if err == nil {
		return size, nil
	}
	if cause := context.Cause(body.ctx); cause != nil {
		err = cause
	} else if body.streaming && (!errors.Is(err, io.EOF) || body.chatCompletions && !body.terminal) {
		err = modelStreamInterrupted
	} else if !errors.Is(err, io.EOF) {
		err = modelConnectionFailed
	}
	if body.clock != nil {
		body.clock.stop()
	}
	return size, err
}

func (body *modelResponseBody) recordProgress() {
	if body.clock != nil {
		body.clock.received()
	}
	if body.progress != nil {
		body.progress.received()
	}
}

func (body *modelResponseBody) observeFrames(chunk []byte) (int, error) {
	accepted := 0
	for len(chunk) > 0 {
		line, remaining, complete := bytes.Cut(chunk, []byte("\n"))
		if len(body.frame)+len(line) > responseFrameLimit {
			return accepted, modelInvalidResponse
		}
		if !complete {
			body.frame = append(body.frame, line...)
			return accepted + len(chunk), nil
		}
		lineBytes := len(chunk) - len(remaining)
		if len(body.frame) != 0 {
			body.frame = append(body.frame, line...)
			line = body.frame
			body.frame = body.frame[:0]
		}
		chunk = remaining
		payload, found := bytes.CutPrefix(bytes.TrimSpace(line), []byte("data:"))
		if !found {
			accepted += lineBytes
			continue
		}
		payload = bytes.TrimSpace(payload)
		if bytes.Equal(payload, []byte("[DONE]")) {
			if body.chatCompletions && body.pendingTool {
				return accepted, modelStreamInterrupted
			}
			body.terminal = true
			body.recordProgress()
			accepted += lineBytes
			continue
		}
		var event struct {
			Type    string `json:"type"`
			Choices []struct {
				FinishReason string                     `json:"finish_reason"`
				Delta        map[string]json.RawMessage `json:"delta"`
			} `json:"choices"`
			Usage json.RawMessage  `json:"usage"`
			Error *responseFailure `json:"error"`
		}
		if len(payload) == 0 {
			accepted += lineBytes
			continue
		}
		if json.Unmarshal(payload, &event) != nil {
			return accepted, modelInvalidResponse
		}
		if body.chatCompletions && event.Error != nil {
			if isContextLimitCode(event.Error.Code) {
				return accepted, contextWindowExceeded
			}
			return accepted, modelProviderFailed
		}
		advanced := strings.HasPrefix(event.Type, "response.") || event.Type == "error" || len(event.Usage) != 0 && string(event.Usage) != "null"
		for _, choice := range event.Choices {
			for key, value := range choice.Delta {
				if string(value) != "null" && string(value) != `""` && string(value) != "[]" {
					advanced = true
					if key == "tool_calls" || key == "function_call" {
						body.pendingTool, body.terminal = true, false
					}
				}
			}
			if choice.FinishReason != "" {
				if choice.FinishReason == "length" || choice.FinishReason == "content_filter" {
					return accepted, modelOutputIncomplete
				}
				body.terminal, body.pendingTool = true, false
				advanced = true
			}
		}
		if advanced {
			body.recordProgress()
		}
		accepted += lineBytes
	}
	return accepted, nil
}

func modelStatusError(status int) error {
	switch {
	case status == http.StatusUnauthorized || status == http.StatusForbidden:
		return modelAuthorizationFailed
	case status == http.StatusTooManyRequests:
		return modelRateLimited
	case status >= http.StatusInternalServerError:
		return modelProviderFailed
	default:
		return modelUnavailable
	}
}

func normalizeModelError(err error) error {
	var rateLimit *modelRetryAfter
	if errors.As(err, &rateLimit) {
		return rateLimit
	}
	if isModelContextLimit(err) {
		return contextWindowExceeded
	}
	for _, known := range []error{modelFirstResponseTimeout, modelStreamIdle, modelRequestTimeout, modelStreamInterrupted, modelInvalidResponse, modelOutputIncomplete, modelRateLimited, modelProviderFailed, modelAuthorizationFailed, modelConnectionFailed} {
		if errors.Is(err, known) {
			return known
		}
	}
	if _, _, status := modelAPIErrorDetails(err); status != 0 {
		return modelStatusError(status)
	}
	var requestError *openaiapi.RequestError
	if errors.As(err, &requestError) {
		return modelStatusError(requestError.HTTPStatusCode)
	}
	var invalidJSON *json.SyntaxError
	if errors.As(err, &invalidJSON) {
		return modelInvalidResponse
	}
	return modelUnavailable
}

func isStreamingUnsupported(err error) bool {
	if errors.Is(err, modelStreamingUnsupported) {
		return true
	}
	code, parameter, _ := modelAPIErrorDetails(err)
	return streamingUnsupported(code, parameter)
}

func modelAPIErrorDetails(err error) (string, string, int) {
	var sdkFailure *openaiapi.APIError
	var adapterFailure *openaimodel.APIError
	var errorCode any
	var param *string
	var status int
	switch {
	case errors.As(err, &sdkFailure):
		errorCode, param, status = sdkFailure.Code, sdkFailure.Param, sdkFailure.HTTPStatusCode
	case errors.As(err, &adapterFailure):
		errorCode, param, status = adapterFailure.Code, adapterFailure.Param, adapterFailure.HTTPStatusCode
	}
	code, _ := errorCode.(string)
	var parameter string
	if param != nil {
		parameter = *param
	}
	return code, parameter, status
}

func streamingUnsupported(code, parameter string) bool {
	switch strings.ToLower(code) {
	case "streaming_not_supported", "stream_not_supported", "unsupported_streaming":
		return true
	case "unsupported_parameter":
		return parameter == "stream"
	default:
		return false
	}
}

const modelRetryLimit = 4

func retryableModelError(err error, sent bool) bool {
	if sent {
		return false
	}
	for _, failure := range []error{modelConnectionFailed, modelRateLimited, modelProviderFailed, modelFirstResponseTimeout, modelStreamInterrupted, modelStreamIdle} {
		if errors.Is(err, failure) {
			return true
		}
	}
	return false
}

func waitForModelRetry(ctx context.Context, err error, attempt int, sent bool) bool {
	if attempt >= modelRetryLimit || !retryableModelError(normalizeModelError(err), sent) {
		return false
	}
	base := time.Second << attempt
	delay := base + rand.N(base/4)
	var limited *modelRetryAfter
	if errors.As(err, &limited) && limited.delay >= 0 {
		delay = limited.delay
	}
	timer := time.NewTimer(delay)
	defer timer.Stop()
	select {
	case <-ctx.Done():
		return false
	case <-timer.C:
		return true
	}
}
