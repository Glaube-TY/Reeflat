package main

import (
	"bufio"
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"io"
	"sync"

	"github.com/Glaube-TY/Reeflat/kernel/broker"
)

// serve multiplexes bounded native requests; each mutation still uses the same Broker and storage fences.
func serve(parent context.Context, input io.ReadCloser, output io.Writer, handle func(context.Context, []byte) broker.Response) error {
	return serveWithSystem(parent, input, output, handle, nil)
}

func serveWithSystem(parent context.Context, input io.ReadCloser, output io.Writer, handle func(context.Context, []byte) broker.Response, bridge *systemBridge, beforeDrain ...func()) error {
	ctx, cancel := context.WithCancel(parent)
	defer cancel()
	defer input.Close()
	stop := context.AfterFunc(ctx, func() { _ = input.Close() })
	defer stop()
	encoder := json.NewEncoder(output)
	encoder.SetEscapeHTML(false)
	var outputMu sync.Mutex
	var outputErr error
	send := func(response any) error {
		outputMu.Lock()
		defer outputMu.Unlock()
		if outputErr == nil {
			outputErr = encoder.Encode(response)
			if outputErr != nil {
				cancel()
			}
		}
		return outputErr
	}
	if bridge != nil {
		bridge.mu.Lock()
		bridge.send = send
		bridge.mu.Unlock()
		defer bridge.close()
	}
	scanner := bufio.NewScanner(input)
	scanner.Buffer(make([]byte, 4096), 6*1024*1024)
	slots := make(chan struct{}, 16)
	var pending sync.WaitGroup
	var transportErr error
	for scanner.Scan() {
		packet := bytes.Clone(scanner.Bytes())
		if bridge != nil {
			handled, err := bridge.receive(packet)
			if err != nil {
				transportErr = err
				cancel()
				break
			}
			if handled {
				continue
			}
		}
		select {
		case slots <- struct{}{}:
			callContext, finish := ctx, func() {}
			if bridge != nil {
				var id string
				var err error
				callContext, finish, id, err = bridge.workerScope(ctx, packet)
				if err != nil {
					<-slots
					send(broker.Response{ID: id, Code: broker.ErrorCode(err)})
					continue
				}
			}
			pending.Add(1)
			go func() {
				defer pending.Done()
				defer func() { <-slots }()
				defer finish()
				send(handle(callContext, packet))
			}()
		default:
			var request struct {
				ID string `json:"id"`
			}
			code := "capability_unavailable"
			if json.Unmarshal(packet, &request) != nil || len(request.ID) > 128 {
				request.ID, code = "", "invalid_argument"
			}
			send(broker.Response{ID: request.ID, Code: code})
		}
		if ctx.Err() != nil {
			break
		}
	}
	// EOF stops admission, not accepted writes; drain them before releasing the Root.
	scanErr := scanner.Err()
	if scanErr != nil {
		cancel()
	}
	if bridge != nil {
		bridge.close()
	}
	for _, quiesce := range beforeDrain {
		quiesce()
	}
	pending.Wait()
	return errors.Join(outputErr, scanErr, transportErr, parent.Err())
}
