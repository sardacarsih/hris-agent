$ErrorActionPreference='Stop'
if(!$env:HRIS_FIXTURE -or (Test-Path -LiteralPath $env:HRIS_MDB)){throw 'Use fixtures.ps1'}
$cat=New-Object -ComObject ADOX.Catalog
$cat.Create("Provider=Microsoft.Jet.OLEDB.4.0;Data Source=$env:HRIS_MDB")|Out-Null
$c=$cat.ActiveConnection
$c.Execute("CREATE TABLE USERINFO (USERID LONG, Badgenumber TEXT(20), [Name] TEXT(100))")|Out-Null
$c.Execute("CREATE TABLE CHECKINOUT (USERID LONG, CHECKTIME DATETIME, SENSORID LONG, VERIFYCODE LONG)")|Out-Null
$c.Execute("INSERT INTO USERINFO VALUES (1,'00017','Demo')")|Out-Null
foreach($i in 0,1,2,4,5){$c.Execute("INSERT INTO CHECKINOUT VALUES (1, Date()-$i+TimeSerial(7,15,12),3,1)")|Out-Null}
$c.Close()
