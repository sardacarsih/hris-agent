-- Disposable fixture only. Temporary names shadow tables for this session.
CREATE TEMP TABLE bench_punch AS
SELECT n % 1000 AS userid, timestamp '2026-12-16' - n * interval '1 second' AS checktime,
       (n%4)::text AS checktype FROM generate_series(1,259200) n;
DO $$
BEGIN
    IF current_setting('server_version_num')::int >= 110000 THEN
        EXECUTE 'CREATE INDEX ON bench_punch(checktime,userid) INCLUDE(checktype)';
    ELSE
        CREATE INDEX ON bench_punch(checktime,userid);
    END IF;
END $$;
VACUUM ANALYZE bench_punch;
CREATE TEMP TABLE measurements(label text,ms numeric,rows_read int,plan text,buffers int);
DO $$
DECLARE
    test record;
    output json;
BEGIN
    FOR i IN 0..20 LOOP
        FOR test IN SELECT * FROM (VALUES
            ('before', '00:00', 'checktime,userid'),
            ('after_full', '00:00', 'c.checktime,c.userid'),
            ('after_window', '23:45', 'c.checktime,c.userid')
        ) AS scenario(label,from_time,ordering) LOOP
            EXECUTE format('EXPLAIN (ANALYZE,BUFFERS,FORMAT JSON)
                SELECT userid::text,checktime::timestamp,COALESCE(checktype::text,'''')
                FROM bench_punch c WHERE checktime >= %L AND checktime < ''2026-12-16''
                ORDER BY %s', '2026-12-15 '||test.from_time, test.ordering) INTO output;
            IF i>0 THEN
                INSERT INTO measurements VALUES(test.label,coalesce(output->0->>'Execution Time',output->0->>'Total Runtime')::numeric,
                    (output->0->'Plan'->>'Actual Rows')::numeric::int,output->0->'Plan'->>'Node Type',
                    (output->0->'Plan'->>'Local Hit Blocks')::numeric::int);
            END IF;
        END LOOP;
    END LOOP;
END $$;
SELECT label,plan,count(*) AS samples,rows_read,round(avg(buffers)) AS buffer_hits,
       (array_agg(ms ORDER BY ms))[ceil(count(*)*0.50)::int] AS p50_ms,
       (array_agg(ms ORDER BY ms))[ceil(count(*)*0.95)::int] AS p95_ms
FROM measurements GROUP BY label,plan,rows_read ORDER BY label;
