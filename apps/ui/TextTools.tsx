import { host, mount, Text, View } from "nsh";
import { Input } from "nsh/base";

mount(() => {
  const scope = globalThis as { logicOnly?: number; viewOnly?: number };
  scope.viewOnly = 1;
  host.call("session", "read").then(
    () => host.post("result", "unexpected"),
    () => host.post("result", scope.logicOnly === undefined ? "denied" : "shared")
  );
  return <View class="flex-row items-center">
    <Text>Text</Text><Input value="Hello" maxLength={512} />
    <View role="button" disabled><Text>Format</Text></View>
    <View role="button" disabled><Text>Preview</Text></View>
  </View>;
});
