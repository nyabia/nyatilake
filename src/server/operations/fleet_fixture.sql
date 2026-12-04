SET LOCAL plpgsql.check_asserts = on;
INSERT INTO extension_packages(id,digest,manifest,approved,enabled,generation)
VALUES ('test.ops',repeat('a',64),'{"capabilities":["registration-capacity"],"operations":["registration.capacity/v1"]}',ARRAY['registration-capacity'],true,1);
CREATE FUNCTION pg_temp.resample() RETURNS void LANGUAGE plpgsql AS $$
BEGIN
    UPDATE operations_sample SET last_tick = 'epoch';
    ASSERT operations_sample_fleet(), 'sample accepted';
END $$;
DO $$ BEGIN
    ASSERT operations_admit(), 'metrics-only never blocks';
    INSERT INTO operations_policy(package_id,users_per_web,jobs_per_worker,max_age_seconds) VALUES ('test.ops',5,2,60);
    ASSERT NOT operations_capacity_open(), 'configured but unobserved must not open';
    INSERT INTO operations_nodes(node_id,role,observed_at,scheduler_ms,pool_used,pool_limit,pool_waiting,parallelism,cpu_percent) VALUES
        ('w','web',now(),0,0,2,0,2,5), ('p','worker',now()-interval '1 minute',0,0,2,0,2,5), ('retire','all',now()-interval '2 days',0,0,2,0,2,5);
    PERFORM pg_temp.resample();
    ASSERT NOT EXISTS (SELECT FROM operations_nodes WHERE node_id='retire'), 'expired identities pruned';
    ASSERT (SELECT reason='no_worker' FROM operations_policy), 'stale worker contributes no capacity';
    UPDATE operations_nodes SET observed_at=now(), cpu_percent=92 WHERE node_id='p';
    PERFORM pg_temp.resample();
    ASSERT (SELECT reason='no_worker' FROM operations_policy), 'CPU-saturated worker excluded';
    UPDATE operations_nodes SET cpu_percent=10, pool_waiting=1 WHERE node_id='p';
    PERFORM pg_temp.resample();
    ASSERT (SELECT reason='no_worker' FROM operations_policy), 'DB pressure excludes worker';
    UPDATE operations_nodes SET pool_waiting=0 WHERE node_id='p';
    INSERT INTO accounts(id,username,display_name,password_hash) SELECT 'act'||i,'act'||i,'Local','!' FROM generate_series(1,5) i;
    ASSERT operations_touch('act1'); ASSERT NOT operations_touch('act1'), 'repeated authenticated use is coalesced';
    INSERT INTO operations_activity VALUES ('act5',now()-interval '24 hours 1 minute');
    PERFORM pg_temp.resample();
    ASSERT (SELECT active_users=1 FROM operations_sample), 'distinct logged-in activity only, half-open 24h window';
    ASSERT NOT operations_capacity_open(), 'single healthy sample cannot open';
    UPDATE operations_policy SET cool_since=now()-interval '31 seconds';
    PERFORM pg_temp.resample();
    ASSERT operations_admit(), 'sustained health can open';
    PERFORM operations_touch('act'||i) FROM generate_series(2,5) i;
    ASSERT NOT operations_admit(), 'new activity reserves room between samples';
    PERFORM pg_temp.resample(); ASSERT (SELECT reason='users' FROM operations_policy);
    UPDATE operations_policy SET users_per_web=6;
    PERFORM pg_temp.resample(); ASSERT (SELECT reason='hysteresis' FROM operations_policy), '5/6 occupied is insufficient margin';
    UPDATE operations_policy SET users_per_web=10;
    INSERT INTO outbox (id,event_type,object_id,object_version,payload,created_at) VALUES ('q','fixture','q',1,'{}',now()-interval '80 seconds');
    PERFORM pg_temp.resample(); ASSERT (SELECT reason='age' FROM operations_policy);
    INSERT INTO outbox (id,event_type,object_id,object_version,payload) VALUES ('q2','fixture','q2',1,'{}');
    PERFORM pg_temp.resample(); ASSERT (SELECT reason='depth' FROM operations_policy);
    DELETE FROM outbox; PERFORM pg_temp.resample();
    UPDATE operations_policy SET cool_since=now()-interval '31 seconds'; PERFORM pg_temp.resample();
    ASSERT operations_capacity_open();
    UPDATE operations_policy SET valid_until=now()-interval '1 second';
    ASSERT NOT operations_capacity_open(), 'absent reporters cannot leave a stale lease open';
    PERFORM pg_temp.resample(); ASSERT NOT operations_capacity_open(), 'fresh report after gap restarts debounce';
    UPDATE extension_packages SET enabled=false; ASSERT operations_admit(), 'disabled policy is inert';
    UPDATE extension_packages SET enabled=true, generation=3; ASSERT NOT operations_admit(), 'reactivation cannot reuse previous generation';
    UPDATE extension_packages SET approved='{}'; ASSERT operations_admit(), 'unapproved policy is inert';
    DELETE FROM extension_packages; ASSERT NOT EXISTS (SELECT FROM operations_policy), 'uninstall clears thresholds';
END $$;
