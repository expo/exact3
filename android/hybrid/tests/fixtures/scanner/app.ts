import { read as first } from "local/counter";
import { read as second } from "local/other";

export async function lookup(): Promise<string> {
  const label = await first({ label: "Shop" });
  return await second({ label });
}
