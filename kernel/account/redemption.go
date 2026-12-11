package account

import (
	"context"
	"encoding/json"
	"errors"
	"net/http"
	"strings"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

type Redemption struct {
	ID               string  `json:"id"`
	Membership       string  `json:"membership"`
	ExpiresAtApplied *string `json:"expiresAtApplied"`
	RedeemedAt       string  `json:"redeemedAt"`
	Replayed         *bool   `json:"replayed"`
}

func (c *Client) Redeem(ctx context.Context, session *Session, code string) (*Session, Redemption, error) {
	if session == nil {
		return nil, Redemption{}, ErrAuthentication
	}
	if !c.reeflat || !session.Status().RedemptionAvailable {
		return nil, Redemption{}, &APIError{Code: "redemption_disabled"}
	}
	code = strings.Trim(code, "\t\n\v\f\r ")
	if len(code) == 0 || len(code) > 64 {
		return nil, Redemption{}, errors.New("invalid_argument")
	}
	source, err := c.send(ctx, http.MethodPost, redemptionPath, session.access, map[string]string{"code": code})
	if err != nil {
		return nil, Redemption{}, err
	}
	var reply struct {
		accountWire
		Redemption Redemption `json:"redemption"`
	}
	var fields map[string]json.RawMessage
	if decodeAccountPayload(source, &reply, &reply.accountWire, "redemption") != nil ||
		reply.RedemptionAvailable == nil || contract.Decode(source, &fields) != nil ||
		exactObject(fields["redemption"], []string{"id", "membership", "expiresAtApplied", "redeemedAt", "replayed"}, &reply.Redemption) != nil ||
		!reply.Redemption.valid() {
		return nil, Redemption{}, responseFailure(http.MethodPost, ErrProtocol)
	}
	if reply.Account.ID != session.AccountID() {
		return nil, Redemption{}, responseFailure(http.MethodPost, ErrConflict)
	}
	return reply.withCredentials(*session), reply.Redemption, nil
}

func (redemption Redemption) valid() bool {
	if !contract.IsID(redemption.ID) || redemption.Replayed == nil {
		return false
	}
	if _, err := parseAccountTime(redemption.RedeemedAt); err != nil {
		return false
	}
	if redemption.Membership == "permanent" {
		return redemption.ExpiresAtApplied == nil
	}
	if redemption.Membership != "term" || redemption.ExpiresAtApplied == nil {
		return false
	}
	_, err := parseAccountTime(*redemption.ExpiresAtApplied)
	return err == nil
}
