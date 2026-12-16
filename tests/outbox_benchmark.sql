-- Optional server-only measurement for PostgreSQL 11+. For 9.3 use fixtures.ps1 -Benchmark.
-- Disposable fixture only. Measure isolated INSERT + COMMIT times.
CREATE TEMP TABLE trigger_time(enabled boolean,elapsed_ms numeric);
DO $$
DECLARE
 started timestamptz;
 mode boolean;
BEGIN
 IF current_database()<>'outbox_test' OR current_user<>'demo' OR inet_server_addr()<>'127.0.0.1'::inet THEN
    RAISE EXCEPTION 'Disposable loopback fixture required';
 END IF;
 FOREACH mode IN ARRAY ARRAY[false,true] LOOP
   IF mode THEN
     ALTER TABLE public.checkinout ENABLE TRIGGER trg_hris_attendance;
   ELSE
     ALTER TABLE public.checkinout DISABLE TRIGGER trg_hris_attendance;
   END IF;
   COMMIT;
   FOR i IN 1..1010 LOOP
     started=clock_timestamp();
     INSERT INTO public.checkinout VALUES (i,now()+i*interval '1 second','A');
     COMMIT;
     IF i>10 THEN
       INSERT INTO trigger_time VALUES (mode,extract(epoch FROM clock_timestamp()-started)*1000);
       COMMIT;
     END IF;
   END LOOP;
 END LOOP;
END $$;
SELECT enabled,count(*),percentile_disc(0.5) within group(order by elapsed_ms) AS p50_ms,
       percentile_disc(0.95) within group(order by elapsed_ms) AS p95_ms
FROM trigger_time GROUP BY enabled;
