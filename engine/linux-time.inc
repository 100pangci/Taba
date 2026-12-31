// Taba, 2026-12-30. Linux change to 7-Zip 26.06 CPP/Common/MyWindows.cpp
// (Igor Pavlov, GNU LGPL 2.1 or later, see License.txt and COPYING.txt).
// Replace the complete TIME_GetBias function with this source, retaining
// the original DST rule. Rebuild the Format7zF bundle with makefile.gcc.
static LONG TIME_GetBias()
{
  const time_t utc = time(NULL);
  struct tm local, universal;
  if (!localtime_r(&utc, &local) || !gmtime_r(&utc, &universal))
    return 0;
  universal.tm_isdst = local.tm_isdst;
  return (LONG)(mktime(&universal) - utc);
}
