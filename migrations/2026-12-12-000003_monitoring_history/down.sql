DROP TRIGGER monitoring_peer_observation ON federation_peer_traffic;
DROP FUNCTION monitoring_capture_peer_traffic();
DROP FUNCTION monitoring_sample_queues(bigint, bigint, bigint, bigint);
DROP TABLE monitoring_peer_hourly;
DROP TABLE monitoring_queue_samples;
DROP VIEW monitoring_queue_now;
