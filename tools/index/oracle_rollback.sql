-- Removes only the index created by tools/index/oracle.sql. Data is untouched.
WHENEVER SQLERROR EXIT FAILURE
ALTER SESSION SET DDL_LOCK_TIMEOUT = 10;
DROP INDEX HRD_FINGER_IDK_ABS_IX ONLINE;
