package contract

import "encoding/json"

// MarshalJSON preserves native DTO field order using the shared scalar encoding.
func MarshalJSON(value any) ([]byte, error) {
	encoded, err := json.Marshal(value)
	if err != nil {
		return nil, err
	}
	return NormalizeJSON(encoded)
}
