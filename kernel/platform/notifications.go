package platform

import (
	"context"
	"errors"
)

var ErrNotificationPermission = errors.New("notification permission denied")
var ErrNotificationPaused = errors.New("notification policy changed")

type NotificationAlarms interface {
	PublishNotificationAlarms(string) bool
	ClearNotificationAlarms()
	NotificationAlarmsForeground() bool
	ClaimNotificationAlarms(string) bool
	NotificationAlarmStatus() NotificationAlarmStatus
}

type NotificationAlarmStatus struct {
	BackgroundMode        string `json:"backgroundMode"`
	ExactAlarmState       string `json:"exactAlarmState"`
	BackgroundPlanExpired bool   `json:"backgroundPlanExpired"`
}

type NotificationChanges interface {
	NotificationsChanged()
}

type NotificationPermission interface {
	NotificationPermissionState() string
}

// NotificationSender is an optional trusted host port; plugins contribute declared plans.
type Notification struct {
	Key     string            `json:"key"`
	Token   string            `json:"token"`
	Version int64             `json:"version"`
	Count   int               `json:"count"`
	Preview bool              `json:"preview"`
	Title   map[string]string `json:"title"`
	Body    map[string]string `json:"body"`
}
type NotificationSender interface {
	Notify(context.Context, Notification) error
}
