import { host, mount, signal, Text, View } from "nsh";
import { Input } from "./FormControls";

mount(() => {
  const scope = globalThis as { logicOnly?: number; viewOnly?: number };
  scope.viewOnly = 1;
  const outcome=signal("");
  host.call("session", "read").then(
    () => outcome.set("unexpected"),
    () => outcome.set(scope.logicOnly === undefined ? "denied" : "shared")
  );
  return <View class="flex-row items-center">
    <Text>{outcome()}</Text><Text>Text</Text><Input value="Hello" maxLength={512} />
    <View role="button" disabled><Text>Format</Text></View>
    <View role="button" disabled><Text>Preview</Text></View>
  </View>;
});
