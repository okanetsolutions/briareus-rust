// Resource identifiers shared by the resource script and the app.
#ifndef BRIAREUS_RESOURCE_H
#define BRIAREUS_RESOURCE_H

// The version comes from the workspace Cargo.toml: build.rs writes APP_VERSION_COMMAS and APP_VERSION_STRING into
// version.h in its output directory, which rc.exe finds on its include path.
#include "version.h"

#define IDI_APP                 101
#define IDR_MANIFEST            2

#define IDC_MODEL               204
#define IDC_EFFORT              205
#define IDC_NOTE                206
#define IDC_START               208
#define IDC_MIC                 209
#define IDC_MODEL_LABEL         210
#define IDC_EFFORT_LABEL        211
#define IDC_RECORDING           215

#define IDD_RENAME              300
#define IDC_TITLE               301
#define IDC_TITLE_LABEL         302

#define IDD_ACTION_INPUT        500
#define IDC_INPUT               501
#define IDC_HINT                502
#define IDC_PROMPT_LIBRARY      503

#define IDD_EDIT_ITEM           700
#define IDC_EDIT_TITLE          701
#define IDC_EDIT_BODY           702
#define IDC_EDIT_TITLE_LABEL    703
#define IDC_EDIT_BODY_LABEL     704

#define IDD_USAGE_RANGE         800
#define IDC_USAGE_FROM          801
#define IDC_USAGE_TO            802

#define IDD_MAIL_REPLY          900
#define IDD_ACTION_RUNTIME      1000

#define IDD_EDIT_MEMORY         1100
#define IDC_MEMORY_NAME         1101
#define IDC_MEMORY_TYPE         1102
#define IDC_MEMORY_DESCRIPTION  1103
#define IDC_MEMORY_BODY         1104
#define IDD_MERGE_MEMORIES      1200

#define IDS_APP_TITLE           1000

#endif
