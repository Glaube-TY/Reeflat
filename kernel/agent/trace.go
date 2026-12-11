package agent

import (
	"context"
	"encoding/json"
	"errors"
	"regexp"
	"strconv"
	"strings"
	"time"
	"unicode"

	"github.com/cloudwego/eino/components/tool"
	"github.com/cloudwego/eino/compose"
	"github.com/cloudwego/eino/schema"

	"github.com/Glaube-TY/Reeflat/kernel/broker"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

const executionTraceLimit = 256
const toolCallTimeout = 60 * time.Second
const reasoningTextLimit = 1800
const executionTraceDetailBudget = 120 << 10

type ExecutionStep struct {
	ID            string            `json:"id,omitempty"`
	Kind          string            `json:"kind,omitempty"`
	Tool          string            `json:"tool,omitempty"`
	Operation     string            `json:"operation,omitempty"`
	ErrorCode     string            `json:"errorCode,omitempty"`
	State         string            `json:"state,omitempty"`
	StartedAtMS   int64             `json:"startedAtMs,omitempty"`
	DurationMS    int64             `json:"durationMs,omitempty"`
	ArgumentCount int               `json:"argumentCount,omitempty"`
	InputScope    string            `json:"inputScope,omitempty"`
	RangeDays     int               `json:"rangeDays,omitempty"`
	Count         int               `json:"count"`
	HasCount      bool              `json:"hasCount,omitempty"`
	Result        string            `json:"result,omitempty"`
	Text          string            `json:"text,omitempty"`
	References    []EntityReference `json:"references,omitempty"`
}

func boundTraceDetails(steps []ExecutionStep) {
	remaining := executionTraceDetailBudget
	for index := len(steps) - 1; index >= 0; index-- {
		step := &steps[index]
		detailBytes := len(step.Text) * 2
		for _, reference := range step.References {
			detailBytes += len(reference.Title)*2 + len(reference.EntityID) + len(reference.PluginKey) + 48
		}
		if detailBytes > remaining && step.State != "running" {
			step.Text, step.References = "", nil
		} else {
			remaining -= detailBytes
		}
	}
}

func (s *Service) traceChanged(current *run, step *ExecutionStep) {
	s.event(current, "trace", "", step.Tool)
	current.events[len(current.events)-1].StepID = step.ID
}

func (s *Service) startTraceStep(current *run, kind, name string, argumentCount int) int {
	index := len(current.snapshot.Steps)
	if index >= executionTraceLimit || current.snapshot.State != "running" {
		return -1
	}
	current.snapshot.Steps = append(current.snapshot.Steps, ExecutionStep{
		ID: strconv.Itoa(index + 1), Kind: kind, Tool: name, State: "running",
		StartedAtMS: time.Now().UnixMilli(), ArgumentCount: argumentCount,
	})
	s.traceChanged(current, &current.snapshot.Steps[index])
	return index
}

func (s *Service) finishTraceStep(current *run, index int, state, result string) {
	if index < 0 {
		return
	}
	step := &current.snapshot.Steps[index]
	if step.State != "running" {
		return
	}
	step.State, step.Result = state, result
	step.DurationMS = max(0, time.Now().UnixMilli()-step.StartedAtMS)
	s.traceChanged(current, step)
}

func (current *run) activeTraceTool(name string) *ExecutionStep {
	for index := len(current.snapshot.Steps) - 1; index >= 0; index-- {
		step := &current.snapshot.Steps[index]
		if step.Kind == "tool" && step.Tool == name && step.State == "running" {
			return step
		}
	}
	return nil
}

func (s *Service) traceToolInput(current *run, name, scope string, days int) {
	s.mutex.Lock()
	defer s.mutex.Unlock()
	if step := current.activeTraceTool(name); step != nil {
		step.InputScope, step.RangeDays = scope, days
		s.traceChanged(current, step)
	}
}

func (s *Service) traceCatalogOperation(current *run, operation string) {
	s.mutex.Lock()
	defer s.mutex.Unlock()
	if step := current.activeTraceTool("plugin_catalog_invoke"); step != nil {
		step.Operation = operation
		s.traceChanged(current, step)
	}
}

func (s *Service) traceTools(current *run) compose.InvokableToolMiddleware {
	return func(next compose.InvokableToolEndpoint) compose.InvokableToolEndpoint {
		return func(ctx context.Context, input *compose.ToolInput) (*compose.ToolOutput, error) {
			if interrupted, hasPlanID, planID := tool.GetInterruptState[string](ctx); interrupted {
				plan, found := ctx.Value(confirmationResumeKey{}).(Confirmation)
				if !hasPlanID || !found || plan.ID != planID || plan.RunID != current.recovery.RunID {
					return nil, storage.ErrConflict
				}
				receipt, _ := confirmationReceipt(plan)
				output := &compose.ToolOutput{Result: receipt}
				s.mutex.Lock()
				defer s.mutex.Unlock()
				current.recovery.ApprovalResumeID = ""
				if err := s.persistToolResult(ctx, current, input, output); err != nil {
					return nil, err
				}
				return output, nil
			}
			if err := ctx.Err(); err != nil {
				return nil, err
			}
			var arguments map[string]json.RawMessage
			if len(input.Arguments) <= 12000 {
				_ = json.Unmarshal([]byte(input.Arguments), &arguments)
			}
			s.mutex.Lock()
			index := s.startTraceStep(current, "tool", input.Name, len(arguments))
			current.snapshot.Tool = input.Name
			failure := current.recovery.Loop.begin(input.Name, input.Arguments)
			s.mutex.Unlock()

			var output *compose.ToolOutput
			if failure == nil {
				toolCtx, cancel := context.WithTimeout(ctx, toolCallTimeout)
				output, failure = next(toolCtx, input)
				timedOut := errors.Is(failure, context.DeadlineExceeded) && errors.Is(toolCtx.Err(), context.DeadlineExceeded) && ctx.Err() == nil
				cancel()
				switch {
				case timedOut:
					output, failure = &compose.ToolOutput{Result: `{"error":"tool_timeout"}`}, nil
				case failure != nil && broker.ErrorCode(failure) == "invalid_argument":
					output, failure = &compose.ToolOutput{Result: `{"error":"invalid_argument","stage":"input"}`}, nil
				}
			}
			state, result, errorCode := traceToolResult(output, failure)
			s.mutex.Lock()
			defer s.mutex.Unlock()
			if interruptPlanID, interrupted := compose.IsInterruptRerunError(failure); interrupted && current.snapshot.ConfirmationID != "" && interruptPlanID == current.snapshot.ConfirmationID {
				state, result, errorCode = "completed", "approval-required", ""
			}
			if index >= 0 {
				current.snapshot.Steps[index].ErrorCode = errorCode
			}
			current.snapshot.Tool = ""
			s.finishTraceStep(current, index, state, result)
			current.recovery.Loop.observe(errorCode)
			if err := s.persistToolResult(ctx, current, input, output); err != nil {
				return nil, err
			}
			return output, failure
		}
	}
}

func (s *Service) persistToolResult(ctx context.Context, current *run, input *compose.ToolInput, output *compose.ToolOutput) error {
	if output != nil && len(current.recovery.Messages) > 0 {
		current.recovery.Messages = append(current.recovery.Messages,
			schema.ToolMessage(output.Result, input.CallID, schema.WithToolName(input.Name)))
	}
	persistence, cancel := context.WithTimeout(context.WithoutCancel(ctx), 5*time.Second)
	defer cancel()
	if err := s.persistRunLocked(persistence, current); err != nil {
		return runStorageFailed
	}
	return nil
}

func traceToolResult(output *compose.ToolOutput, err error) (state, result, errorCode string) {
	if err != nil {
		return "failed", "", broker.ErrorCode(err)
	}
	if output == nil {
		return "failed", "", "execution_failed"
	}
	var response struct {
		Error   string `json:"error"`
		Status  string `json:"status"`
		Actions []struct {
			Code string `json:"code"`
		} `json:"actions"`
	}
	if len(output.Result) <= 12000 && json.Unmarshal([]byte(output.Result), &response) == nil {
		if response.Error != "" {
			return "failed", "", broker.ErrorCode(errors.New(response.Error))
		}
		if response.Status == "failed" || response.Status == "rejected" {
			if len(response.Actions) == 1 && response.Actions[0].Code != "" {
				errorCode = broker.ErrorCode(errors.New(response.Actions[0].Code))
			}
			return "failed", response.Status, errorCode
		}
		if response.Status == "unknown" || response.Status == "partial" {
			return "failed", response.Status, ""
		}
		if response.Status == "indexing" {
			return "completed", response.Status, ""
		}
	}
	return "completed", "", ""
}

var privateTraceLine = regexp.MustCompile(`(?i)(?:[a-z]:[\\/]|\\\\|\bfile:|(?:^|[^\p{L}\p{N}:/])/(?:[^\s/])|\b(?:authorization|bearer|password|secret|api[ _-]?key|access[ _-]?token|private[ _-]?key)\b|\b(?:sk-|ghp_|github_pat_|AKIA[0-9A-Z]|eyJ[a-z0-9_-]*\.)|\b[a-z0-9_+-]{32,}\b|\b(?:files|database|plugins|themes)[\\/][^\s]+)`)

func sanitizeTraceText(value string) string {
	lines := strings.Split(value, "\n")
	for index, line := range lines {
		if privateTraceLine.MatchString(line) {
			lines[index] = "••••"
		}
	}
	return strings.Map(func(character rune) rune {
		if unicode.IsControl(character) && character != '\n' && character != '\t' {
			return -1
		}
		return character
	}, strings.Join(lines, "\n"))
}

type reasoningTraceSource struct {
	service *Service
	current *run
	secret  string
}

type reasoningTraceKey struct{}

func (source reasoningTraceSource) block() *reasoningTraceBlock {
	return &reasoningTraceBlock{source: source, index: -1, redactor: replyRedactor{secret: source.secret}}
}

type reasoningTraceBlock struct {
	source   reasoningTraceSource
	index    int
	started  bool
	finished bool
	text     string
	redactor replyRedactor
}

func (block *reasoningTraceBlock) push(value string) {
	if block.finished || value == "" || len(block.text) >= reasoningTextLimit {
		return
	}
	block.text += clip(block.redactor.feed(value, false), reasoningTextLimit-len(block.text))
	completePrefix := strings.LastIndexFunc(block.text, unicode.IsSpace)
	preview := ""
	if completePrefix >= 0 {
		preview = sanitizeTraceText(block.text[:completePrefix])
	}
	service, current := block.source.service, block.source.current
	service.mutex.Lock()
	defer service.mutex.Unlock()
	if !block.started {
		block.started = true
		block.index = service.startTraceStep(current, "reasoning", "", 0)
	}
	if block.index >= 0 && current.snapshot.State == "running" {
		step := &current.snapshot.Steps[block.index]
		if step.Text != preview {
			step.Text = preview
			service.traceChanged(current, step)
		}
	}
}

func (block *reasoningTraceBlock) finish(completed bool) {
	if block.finished || block.index < 0 {
		return
	}
	block.finished = true
	service, current := block.source.service, block.source.current
	service.mutex.Lock()
	defer service.mutex.Unlock()
	if current.snapshot.State != "running" {
		return
	}
	step := &current.snapshot.Steps[block.index]
	if completed {
		step.Text = sanitizeTraceText(block.text)
		service.finishTraceStep(current, block.index, "completed", "")
	} else {
		service.finishTraceStep(current, block.index, "failed", "")
	}
}
