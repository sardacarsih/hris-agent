WITH candidates AS (
 SELECT o.event_id FROM hris_agent.attendance_outbox o
 WHERE o.status IN ('PENDING','RETRY') AND o.available_at<=now()
   AND o.operation='INSERT'
   AND NOT EXISTS (
     SELECT 1 FROM hris_agent.attendance_outbox prior
     WHERE prior.userid=o.userid AND prior.event_day=o.event_day
       AND prior.status <> 'DONE' AND prior.event_id < o.event_id
       AND (prior.status='PROCESSING' OR (prior.status IN ('PENDING','RETRY') AND
            (prior.available_at>now() OR prior.available_at>o.available_at)))
   )
 ORDER BY o.available_at,o.event_id
 LIMIT $1 FOR UPDATE OF o SKIP LOCKED
), claimed AS (
 UPDATE hris_agent.attendance_outbox o
 SET status='PROCESSING',claimed_at=clock_timestamp(),claim_token=$2::text::uuid
 FROM candidates c WHERE o.event_id=c.event_id
 RETURNING o.*
)
SELECT c.event_id,c.userid,c.checktime::timestamp,coalesce(c.checktype,''),c.retry_count,
       c.created_at,
       EXISTS(SELECT 1 FROM hris_agent.attendance_outbox x
        WHERE x.operation<>'INSERT' AND x.status='FAILED'
        AND ((x.old_userid=c.userid AND x.old_checktime::date=c.event_day)
          OR (x.userid=c.userid AND x.event_day=c.event_day))) AS correction,
       c.available_at
FROM claimed c ORDER BY c.event_id
