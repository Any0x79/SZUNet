set(ini "${WORK_DIR}/test-off-campus.ini")
file(WRITE "${ini}" "[general]\nprofile=dorm\n[dorm]\nusername=fictional-test-user\ninterface=not-a-real-interface\ngateway_ipv4=192.0.2.1\nallow_insecure_http=true\n")
foreach(mode IN ITEMS --once --check)
  execute_process(COMMAND "${PROGRAM}" --config "${ini}" "${mode}"
    RESULT_VARIABLE status OUTPUT_VARIABLE output ERROR_VARIABLE err TIMEOUT 10)
  if(NOT status STREQUAL "1" OR NOT output MATCHES "Expected IPv4 interface and gateway are not connected" OR NOT err STREQUAL "")
    file(REMOVE "${ini}")
    message(FATAL_ERROR "Unexpected ${mode} result: exit=${status} stdout=${output} stderr=${err}")
  endif()
endforeach()

file(WRITE "${ini}" "[general]\nprofile=auto\n[teaching]\nusername=teaching-test-user\ninterface=not-a-real-interface\ngateway_ipv4=192.0.2.2\n[dorm]\nusername=dorm-test-user\ninterface=not-a-real-interface\ngateway_ipv4=192.0.2.1\nallow_insecure_http=true\n")
foreach(mode IN ITEMS --once --check)
  execute_process(COMMAND "${PROGRAM}" --config "${ini}" --interval 5 "${mode}"
    RESULT_VARIABLE status OUTPUT_VARIABLE output ERROR_VARIABLE err TIMEOUT 10)
  if(NOT status STREQUAL "1" OR NOT output MATCHES "\\[teaching\\] Expected IPv4 interface and gateway are not connected"
     OR NOT output MATCHES "\\[dorm\\] Expected IPv4 interface and gateway are not connected" OR NOT err STREQUAL "")
    message(FATAL_ERROR "Unexpected automatic ${mode} result: exit=${status} stdout=${output} stderr=${err}")
  endif()
endforeach()

execute_process(COMMAND "${PROGRAM}" --config "${ini}"
  RESULT_VARIABLE status OUTPUT_VARIABLE output ERROR_VARIABLE err TIMEOUT 10)
if(NOT status STREQUAL "1" OR NOT output MATCHES "\\[teaching\\] Expected IPv4 interface and gateway are not connected"
   OR NOT output MATCHES "\\[dorm\\] Expected IPv4 interface and gateway are not connected" OR NOT err STREQUAL "")
  message(FATAL_ERROR "Unexpected automatic one-shot result: exit=${status} stdout=${output} stderr=${err}")
endif()

execute_process(COMMAND "${PROGRAM}" --config "${ini}" --check --profile teaching
  RESULT_VARIABLE status OUTPUT_VARIABLE output ERROR_VARIABLE err TIMEOUT 10)
if(NOT status STREQUAL "1" OR NOT output MATCHES "\\[teaching\\]" OR output MATCHES "\\[dorm\\]" OR NOT err STREQUAL "")
  message(FATAL_ERROR "Unexpected profile override result: exit=${status} stdout=${output} stderr=${err}")
endif()

execute_process(COMMAND "${PROGRAM}" --config "${ini}" --check --interval 4
  RESULT_VARIABLE status ERROR_VARIABLE err TIMEOUT 10)
if(NOT status STREQUAL "2" OR NOT err MATCHES "Invalid interval_seconds")
  message(FATAL_ERROR "Unexpected invalid interval result: exit=${status} stderr=${err}")
endif()

execute_process(COMMAND "${PROGRAM}" --config "${ini}" --set-password
  RESULT_VARIABLE status ERROR_VARIABLE err TIMEOUT 10)
if(NOT status STREQUAL "2" OR NOT err MATCHES "Use --set-password with --profile")
  message(FATAL_ERROR "Unexpected automatic password setup result: exit=${status} stderr=${err}")
endif()
file(REMOVE "${ini}")
