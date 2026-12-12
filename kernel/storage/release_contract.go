package storage

import (
	"encoding/json"
	"sync"
)

const (
	rootFormat        = "reeflat-data-root"
	rootFormatVersion = 2
	storeUserVersion  = 1
)

const publishedFormatTwo = `{"launcher":{"format":1,"types":[{"fields":{"kindKey":{"maxLength":32,"minLength":1,"nullable":false,"type":"text"},"target":{"maxLength":2048,"minLength":1,"nullable":false,"type":"text"},"title":{"maxLength":512,"minLength":1,"nullable":false,"type":"text"}},"idKey":"shortcutId","key":"shortcut"}]},"tasks":{"format":1,"types":[{"fields":{"after":{"maxLength":4096,"minLength":0,"nullable":true,"type":"text"},"before":{"maxLength":4096,"minLength":0,"nullable":true,"type":"text"},"kind":{"maxLength":24,"minLength":1,"nullable":false,"type":"text"},"taskId":{"nullable":false,"targetType":"task","type":"reference"},"undoOf":{"maxLength":36,"minLength":36,"nullable":true,"type":"text"}},"idKey":"activityId","key":"activity","uniqueKeys":[["undoOf"]]},{"fields":{"firstOccurrenceKey":{"maxLength":16,"minLength":16,"nullable":false,"type":"text"},"ordinal":{"maximum":9007199254740991,"minimum":0,"nullable":false,"type":"integer"},"recurrence":{"maxLength":4096,"minLength":1,"nullable":false,"type":"text"},"seriesId":{"nullable":false,"targetType":"series","type":"reference"}},"idKey":"phaseId","key":"phase","uniqueKeys":[["ordinal","seriesId"]]},{"fields":{"archived":{"nullable":false,"type":"boolean"},"color":{"maxLength":24,"minLength":0,"nullable":false,"type":"text"},"favorite":{"nullable":false,"type":"boolean"},"name":{"maxLength":128,"minLength":1,"nullable":false,"type":"text"},"sortKey":{"maximum":9007199254740991,"minimum":0,"nullable":false,"type":"integer"}},"idKey":"projectId","key":"project"},{"activeUniqueKeys":[["anchorKind","offsetSecondsBefore","taskId"]],"fields":{"anchorKind":{"maxLength":5,"minLength":1,"nullable":false,"type":"text"},"enabled":{"nullable":false,"type":"boolean"},"offsetSecondsBefore":{"maximum":31536000,"minimum":0,"nullable":false,"type":"integer"},"taskId":{"nullable":false,"targetType":"task","type":"reference"}},"idKey":"reminderId","key":"reminder"},{"fields":{"name":{"maxLength":128,"minLength":1,"nullable":false,"type":"text"},"query":{"maxLength":2048,"minLength":2,"nullable":false,"type":"text"},"sortKey":{"maximum":9007199254740991,"minimum":0,"nullable":false,"type":"integer"}},"idKey":"viewId","key":"saved-view"},{"fields":{"name":{"maxLength":128,"minLength":1,"nullable":false,"type":"text"},"projectId":{"nullable":false,"targetType":"project","type":"reference"},"sortKey":{"maximum":9007199254740991,"minimum":0,"nullable":false,"type":"integer"}},"idKey":"sectionId","key":"section"},{"fields":{"activeRecurrencePhaseId":{"maxLength":36,"minLength":36,"nullable":false,"type":"text"},"pendingAfterOccurrenceKey":{"maxLength":16,"minLength":16,"nullable":true,"type":"text"},"pendingRecurrence":{"maxLength":4096,"minLength":1,"nullable":true,"type":"text"},"priorityKey":{"maxLength":128,"minLength":1,"nullable":true,"type":"text"},"title":{"maxLength":512,"minLength":1,"nullable":false,"type":"text"}},"idKey":"seriesId","key":"series"},{"activeUniqueKeys":[["anchorKind","offsetSecondsBefore","seriesId"]],"fields":{"anchorKind":{"maxLength":5,"minLength":1,"nullable":false,"type":"text"},"enabled":{"nullable":false,"type":"boolean"},"offsetSecondsBefore":{"maximum":31536000,"minimum":0,"nullable":false,"type":"integer"},"seriesId":{"nullable":false,"targetType":"series","type":"reference"}},"idKey":"reminderId","key":"series-reminder"},{"key":"source-reference","reference":{"relationType":"task-reference","sourceIntent":"task-source","targetKind":"task","targetType":"task"}},{"fields":{"color":{"maxLength":24,"minLength":0,"nullable":false,"type":"text"},"name":{"maxLength":128,"minLength":1,"nullable":false,"type":"text"},"sortKey":{"maximum":9007199254740991,"minimum":0,"nullable":false,"type":"integer"}},"idKey":"tagId","key":"tag"},{"fields":{"completedAt":{"nullable":true,"type":"timestamp"},"deferUntil":{"nullable":true,"type":"timestamp"},"dueAt":{"nullable":true,"type":"timestamp"},"occurrenceKey":{"maxLength":16,"minLength":16,"nullable":true,"type":"text"},"parentId":{"nullable":true,"targetType":"task","type":"reference"},"planDay":{"maxLength":10,"minLength":10,"nullable":true,"type":"text"},"priorityKey":{"maxLength":128,"minLength":1,"nullable":true,"type":"text"},"priorityOrder":{"maximum":9007199254740991,"minimum":0,"nullable":false,"type":"integer"},"projectId":{"nullable":true,"targetType":"project","type":"reference"},"recurrencePhaseId":{"nullable":true,"targetType":"phase","type":"reference"},"sectionId":{"nullable":true,"targetType":"section","type":"reference"},"seriesId":{"nullable":true,"targetType":"series","type":"reference"},"someday":{"nullable":false,"type":"boolean"},"sortKey":{"maximum":9007199254740991,"minimum":0,"nullable":false,"type":"integer"},"startAt":{"nullable":true,"type":"timestamp"},"statusKey":{"maxLength":128,"minLength":1,"nullable":false,"type":"text"},"tagIds":{"maxLength":625,"minLength":0,"nullable":false,"type":"text"},"title":{"maxLength":512,"minLength":1,"nullable":false,"type":"text"}},"idKey":"taskId","key":"task","uniqueKeys":[["occurrenceKey","recurrencePhaseId","seriesId"]]}]}}`

var formatTwoPlans = sync.OnceValues(func() ([]*ModulePlan, error) {
	var declarations map[string]json.RawMessage
	if err := json.Unmarshal([]byte(publishedFormatTwo), &declarations); err != nil {
		return nil, err
	}
	plans := make([]*ModulePlan, 0, len(declarations))
	for key, source := range declarations {
		plan, err := CompileModuleStorage(key, source)
		if err != nil {
			return nil, err
		}
		plans = append(plans, plan)
	}
	return plans, nil
})
