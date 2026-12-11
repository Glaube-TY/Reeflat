package contract

import (
	"errors"
	"fmt"
	"regexp"
	"strconv"
	"time"
)

var utcDatePattern = regexp.MustCompile(`^(-?[0-9]{4}|[+-][0-9]{6})-([0-9]{2})-([0-9]{2})T([0-9]{2}):([0-9]{2}):([0-9]{2})\.([0-9]{3}([0-9]{3})?)Z$`)

// ParseUTCTime retains the original UTC millisecond/microsecond spelling, including extended years.
func ParseUTCTime(value string) (time.Time, error) {
	parts := utcDatePattern.FindStringSubmatch(value)
	if parts == nil {
		return time.Time{}, errors.New("invalid_argument")
	}
	numbers := make([]int, 7)
	for i := range numbers {
		numbers[i], _ = strconv.Atoi(parts[i+1])
	}
	year, month, day, hour, minute, second := numbers[0], numbers[1], numbers[2], numbers[3], numbers[4], numbers[5]
	micros := numbers[6]
	if len(parts[7]) == 3 {
		micros *= 1000
	}
	at := time.Date(year, time.Month(month), day, hour, minute, second, micros*1000, time.UTC)
	if year < -271821 || year > 275760 || at.Year() != year || int(at.Month()) != month || at.Day() != day || at.Hour() != hour || at.Minute() != minute || at.Second() != second || at.Nanosecond() != micros*1000 || at.UnixMicro() < -8640000000000000000 || at.UnixMicro() > 8640000000000000000 {
		return time.Time{}, errors.New("invalid_argument")
	}
	y := fmt.Sprintf("%04d", year)
	if year < 0 {
		y = fmt.Sprintf("-%04d", -year)
	}
	if year < -9999 || year > 9999 {
		y = fmt.Sprintf("%+07d", year)
	}
	fraction := fmt.Sprintf("%03d", micros/1000)
	if micros%1000 != 0 {
		fraction = fmt.Sprintf("%06d", micros)
	}
	canonical := fmt.Sprintf("%s-%02d-%02dT%02d:%02d:%02d.%sZ", y, month, day, hour, minute, second, fraction)
	if canonical != value {
		return time.Time{}, errors.New("invalid_argument")
	}
	return at, nil
}
