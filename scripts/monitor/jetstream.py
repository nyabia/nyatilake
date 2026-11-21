#!/usr/bin/env python3
import json
import sys


def queue_streams(snapshot):
    if not isinstance(snapshot, dict) or not isinstance(snapshot.get("account_details"), list):
        raise ValueError("request /jsz?accounts=true&streams=true&consumers=true")
    accounts = snapshot["account_details"]
    if snapshot.get("streams", 0) and not any("stream_detail" in account for account in accounts):
        raise ValueError("stream details are missing")
    durables = {"NYATILAKE_JOBS": "effects", "NYATILAKE_FEDERATION": "deliveries"}
    queues = {stream: [] for stream in durables}
    runtime = "KV_NYATILAKE_RUNTIME"
    queues[runtime] = []
    for account in accounts:
        for stream in account.get("stream_detail", []):
            name = stream["name"]
            if name == runtime:
                state = stream["state"]
                queues[name].append({
                    "retained": state["messages"],
                    "revision": state["last_seq"] if state["messages"] else None,
                    "updated_at": state["last_ts"] if state["messages"] else None,
                })
                continue
            if name not in durables:
                continue
            state = stream["state"]
            if state["consumer_count"] and "consumer_detail" not in stream:
                raise ValueError("consumer details are missing")
            consumer = next(
                (item for item in stream.get("consumer_detail", []) if item["name"] == durables[name]),
                None,
            )
            queues[name].append({
                "messages": state["messages"],
                "bytes": state["bytes"],
                "oldest_message_at": state["first_ts"] if state["messages"] else None,
                "consumer": {
                    "name": durables[name],
                    "pending": consumer["num_pending"],
                    "awaiting_ack": consumer["num_ack_pending"],
                    "redelivered": consumer["num_redelivered"],
                    "waiting_pulls": consumer["num_waiting"],
                } if consumer is not None else None,
            })
    return queues


if __name__ == "__main__":
    try:
        print(json.dumps(queue_streams(json.load(sys.stdin))))
    except (KeyError, TypeError, ValueError) as error:
        sys.exit(f"Could not read JetStream queue metrics: {error}")
